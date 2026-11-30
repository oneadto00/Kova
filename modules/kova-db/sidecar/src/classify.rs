use kova_protocol::scope::EnvTier;
use kova_protocol::security::RiskLevel;
use serde::{Deserialize, Serialize};

/// Detailed statement classification result returned by `query.classify` and used internally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub risk: RiskLevel,
    pub reasons: Vec<String>,
    pub statement_count: usize,
    pub unbounded_keys_warning: bool,
}

/// Classifies a SQL or Redis statement accurately into `Read`, `Mutate`, or `Destructive`.
pub fn classify_statement(driver: &str, statement: &str, env_tier: EnvTier) -> Classification {
    if driver.eq_ignore_ascii_case("redis") {
        return classify_redis(statement, env_tier);
    }
    classify_sql(statement)
}

/// Tokenizes and classifies one or more semicolon-separated SQL statements.
pub fn classify_sql(sql: &str) -> Classification {
    let stmts = split_sql_statements(sql);
    if stmts.is_empty() {
        return Classification {
            risk: RiskLevel::Read,
            reasons: Vec::new(),
            statement_count: 0,
            unbounded_keys_warning: false,
        };
    }

    let mut max_risk = RiskLevel::Read;
    let mut reasons = Vec::new();

    for raw_stmt in &stmts {
        let tokens = tokenize_sql_keywords(raw_stmt);
        if tokens.is_empty() {
            continue;
        }
        let (risk, reason) = classify_single_sql(&tokens);
        if risk > max_risk {
            max_risk = risk;
        }
        if let Some(r) = reason {
            reasons.push(r);
        }
    }

    Classification {
        risk: max_risk,
        reasons,
        statement_count: stmts.len(),
        unbounded_keys_warning: false,
    }
}

fn classify_single_sql(tokens: &[String]) -> (RiskLevel, Option<String>) {
    let first = tokens[0].as_str();
    match first {
        "DROP" | "TRUNCATE" | "PURGE" | "DESTROY" => (
            RiskLevel::Destructive,
            Some(format!("destructive DDL/command `{first}`")),
        ),
        "ALTER" => (
            RiskLevel::Destructive,
            Some("schema mutation `ALTER` marked destructive".to_string()),
        ),
        "DELETE" => {
            if !has_effective_where(tokens) {
                (
                    RiskLevel::Destructive,
                    Some("DELETE without effective WHERE clause".to_string()),
                )
            } else {
                (
                    RiskLevel::Mutate,
                    Some("DELETE with WHERE clause".to_string()),
                )
            }
        }
        "UPDATE" => {
            if !has_effective_where(tokens) {
                (
                    RiskLevel::Destructive,
                    Some("UPDATE without effective WHERE clause".to_string()),
                )
            } else {
                (
                    RiskLevel::Mutate,
                    Some("UPDATE with WHERE clause".to_string()),
                )
            }
        }
        "INSERT" | "REPLACE" | "MERGE" | "UPSERT" | "CREATE" | "GRANT" | "REVOKE" | "VACUUM"
        | "ATTACH" | "DETACH" | "REINDEX" | "COPY" | "LOAD" | "CALL" | "DO" => (
            RiskLevel::Mutate,
            Some(format!("mutating SQL statement `{first}`")),
        ),
        "PRAGMA" => {
            // SQLite `PRAGMA key = val` mutates database settings; `PRAGMA table_info(...)` is read-only.
            if tokens.iter().any(|t| t == "=") {
                (
                    RiskLevel::Mutate,
                    Some("mutating PRAGMA assignment".to_string()),
                )
            } else {
                (RiskLevel::Read, None)
            }
        }
        "WITH" => {
            // Inspect CTE body for embedded DML (`WITH ... DELETE/UPDATE/INSERT`).
            for (idx, tok) in tokens.iter().enumerate() {
                match tok.as_str() {
                    "DROP" | "TRUNCATE" => {
                        return (
                            RiskLevel::Destructive,
                            Some(format!("CTE contains destructive `{tok}`")),
                        );
                    }
                    "DELETE" | "UPDATE" => {
                        let tail = &tokens[idx..];
                        if !has_effective_where(tail) {
                            return (
                                RiskLevel::Destructive,
                                Some(format!("CTE {tok} without WHERE clause")),
                            );
                        }
                        return (RiskLevel::Mutate, Some(format!("CTE contains `{tok}`")));
                    }
                    "INSERT" | "MERGE" => {
                        return (RiskLevel::Mutate, Some(format!("CTE contains `{tok}`")));
                    }
                    _ => {}
                }
            }
            (RiskLevel::Read, None)
        }
        "EXPLAIN" => {
            // `EXPLAIN ANALYZE` on a mutating statement actually executes the statement in PostgreSQL!
            let is_analyze = tokens.get(1).is_some_and(|t| t == "ANALYZE")
                || tokens.iter().take(6).any(|t| t == "ANALYZE");
            if is_analyze {
                if let Some(pos) = tokens.iter().position(|t| {
                    matches!(
                        t.as_str(),
                        "INSERT" | "UPDATE" | "DELETE" | "DROP" | "TRUNCATE" | "ALTER"
                    )
                }) {
                    return classify_single_sql(&tokens[pos..]);
                }
            }
            (RiskLevel::Read, None)
        }
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "VALUES" | "TABLE" => (RiskLevel::Read, None),
        "BEGIN" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" | "SET" => (
            RiskLevel::Mutate,
            Some(format!("session/transaction control `{first}`")),
        ),
        _ => (
            RiskLevel::Mutate,
            Some(format!(
                "unrecognized SQL verb `{first}` conservatively treated as mutate"
            )),
        ),
    }
}

/// Checks whether a `DELETE`/`UPDATE` token stream contains a non-trivial `WHERE` clause.
fn has_effective_where(tokens: &[String]) -> bool {
    let Some(pos) = tokens.iter().position(|t| t == "WHERE") else {
        return false;
    };
    let rest = &tokens[pos + 1..];
    if rest.is_empty() {
        return false;
    }
    // Reject obvious tautologies like `WHERE 1 = 1` or `WHERE TRUE` with no additional predicate.
    if rest.len() == 1 && (rest[0] == "TRUE" || rest[0] == "1") {
        return false;
    }
    if rest.len() == 3 && rest[1] == "=" && rest[0] == rest[2] {
        return false;
    }
    true
}

/// Splits multi-statement SQL cleanly ignoring semicolons inside quotes or comments.
pub fn split_sql_statements(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;

    while i < bytes.len() {
        if !in_single && !in_double && !in_backtick {
            // Line comment `-- ...`
            if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Block comment `/* ... */`
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == b';' {
                let seg = sql[start..i].trim();
                if !seg.is_empty() {
                    out.push(seg.to_string());
                }
                start = i + 1;
                i += 1;
                continue;
            }
        }

        match bytes[i] {
            b'\'' if !in_double && !in_backtick => {
                if in_single && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = !in_single;
            }
            b'"' if !in_single && !in_backtick => {
                in_double = !in_double;
            }
            b'`' if !in_single && !in_double => {
                in_backtick = !in_backtick;
            }
            _ => {}
        }
        i += 1;
    }

    let tail = sql[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Strips SQL comments and replaces quoted string contents so keyword classification cannot be spoofed.
fn tokenize_sql_keywords(stmt: &str) -> Vec<String> {
    let bytes = stmt.as_bytes();
    let mut cleaned = String::with_capacity(stmt.len());
    let mut i = 0;
    while i < bytes.len() {
        // Line comment `--`
        if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            cleaned.push(' ');
            continue;
        }
        // MySQL `#` line comment
        if bytes[i] == b'#' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            cleaned.push(' ');
            continue;
        }
        // Block comment `/* ... */`
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            cleaned.push(' ');
            continue;
        }
        // Single-quoted string literal -> placeholder token `STR`
        if bytes[i] == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            cleaned.push_str(" __STR__ ");
            continue;
        }

        let ch = stmt[i..].chars().next().unwrap();
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cleaned.push(ch.to_ascii_uppercase());
        } else if ch == '=' {
            cleaned.push_str(" = ");
        } else {
            cleaned.push(' ');
        }
        i += ch.len_utf8();
    }

    cleaned.split_whitespace().map(str::to_string).collect()
}

/// Parses a Redis command line supporting single and double quotes.
pub fn parse_redis_command(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut has_token = false;

    for ch in input.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            has_token = true;
            continue;
        }
        if ch == '\\' && in_double {
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            has_token = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            has_token = true;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if has_token {
                args.push(std::mem::take(&mut cur));
                has_token = false;
            }
            continue;
        }
        cur.push(ch);
        has_token = true;
    }
    if has_token {
        args.push(cur);
    }
    args
}

/// Classifies Redis commands into `Read`, `Mutate`, or `Destructive`, guarding against `KEYS *` on prod.
pub fn classify_redis(command_line: &str, env_tier: EnvTier) -> Classification {
    let tokens = parse_redis_command(command_line);
    if tokens.is_empty() {
        return Classification {
            risk: RiskLevel::Read,
            reasons: Vec::new(),
            statement_count: 0,
            unbounded_keys_warning: false,
        };
    }

    let cmd = tokens[0].to_ascii_uppercase();
    let mut unbounded_keys_warning = false;

    let (risk, reason) = match cmd.as_str() {
        "FLUSHALL" | "FLUSHDB" | "DEL" | "UNLINK" | "SWAPDB" | "SHUTDOWN" | "DEBUG" | "CONFIG"
        | "SLAVEOF" | "REPLICAOF" | "ACL" | "MODULE" | "EVAL" | "EVALSHA" | "FCALL" | "SCRIPT" => (
            RiskLevel::Destructive,
            Some(format!("destructive Redis command `{cmd}`")),
        ),
        "KEYS" => {
            unbounded_keys_warning = true;
            if env_tier.is_read_only_default() {
                (
                    RiskLevel::Destructive,
                    Some("unbounded `KEYS` command is forbidden on Staging/Prod; use cursor `SCAN` instead".to_string()),
                )
            } else {
                (
                    RiskLevel::Read,
                    Some("warning: prefer cursor `SCAN` over blocking `KEYS`".to_string()),
                )
            }
        }
        "SET" | "SETEX" | "PSETEX" | "SETNX" | "MSET" | "MSETNX" | "GETSET" | "GETDEL"
        | "APPEND" | "INCR" | "INCRBY" | "INCRBYFLOAT" | "DECR" | "DECRBY" | "HSET" | "HSETNX"
        | "HMSET" | "HDEL" | "HINCRBY" | "LPUSH" | "RPUSH" | "LPOP" | "RPOP" | "LSET" | "LTRIM"
        | "LREM" | "SADD" | "SREM" | "SPOP" | "SMOVE" | "ZADD" | "ZREM" | "ZINCRBY" | "ZPOPMIN"
        | "ZPOPMAX" | "EXPIRE" | "PEXPIRE" | "EXPIREAT" | "PERSIST" | "RENAME" | "RENAMENX"
        | "XADD" | "XDEL" | "XTRIM" | "PUBLISH" | "RESTORE" | "MIGRATE" => (
            RiskLevel::Mutate,
            Some(format!("mutating Redis command `{cmd}`")),
        ),
        "PING" | "ECHO" | "INFO" | "DBSIZE" | "TIME" | "SCAN" | "HSCAN" | "SSCAN" | "ZSCAN"
        | "GET" | "MGET" | "EXISTS" | "TYPE" | "TTL" | "PTTL" | "STRLEN" | "GETRANGE" | "HGET"
        | "HMGET" | "HGETALL" | "HKEYS" | "HVALS" | "HLEN" | "HEXISTS" | "LRANGE" | "LLEN"
        | "LINDEX" | "SMEMBERS" | "SCARD" | "SISMEMBER" | "ZRANGE" | "ZREVRANGE" | "ZCARD"
        | "ZSCORE" | "ZRANK" | "XLEN" | "XRANGE" | "XREVRANGE" | "MEMORY" | "OBJECT" | "SELECT"
        | "CLIENT" => (RiskLevel::Read, None),
        _ => (
            RiskLevel::Mutate,
            Some(format!(
                "unrecognized Redis command `{cmd}` conservatively treated as mutate"
            )),
        ),
    };

    Classification {
        risk,
        reasons: reason.into_iter().collect(),
        statement_count: 1,
        unbounded_keys_warning,
    }
}
