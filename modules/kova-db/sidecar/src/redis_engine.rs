use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::{ConnectionRecord, EnvTier};
use kova_protocol::session::{DataTableColumn, SchemaNode};
use redis::aio::MultiplexedConnection;
use serde_json::{json, Value};

use crate::classify::parse_redis_command;
use crate::state::{CachedResultSet, SidecarState};
use crate::uri::{parse_ssh_tunnel, resolve_secret_field, scrub_secrets};

/// Builds a Redis connection URL in memory without ever logging credentials.
fn build_redis_client(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<(redis::Client, u8, String), RpcError> {
    let tunnel = parse_ssh_tunnel(conn_rec)?;
    let host = if let Some(ref t) = tunnel {
        if t.local_forward_port.is_some() {
            "127.0.0.1".to_string()
        } else {
            conn_rec
                .config_redacted
                .get("host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1")
                .to_string()
        }
    } else {
        conn_rec
            .config_redacted
            .get("host")
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1")
            .to_string()
    };

    let port = tunnel
        .as_ref()
        .and_then(|t| t.local_forward_port)
        .unwrap_or_else(|| {
            conn_rec
                .config_redacted
                .get("port")
                .and_then(|v| v.as_u64())
                .unwrap_or(6379) as u16
        });

    let db_index = conn_rec
        .config_redacted
        .get("dbIndex")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(15) as u8;

    let separator = conn_rec
        .config_redacted
        .get("keySeparator")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(":")
        .to_string();

    let username = conn_rec
        .config_redacted
        .get("username")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let password = resolve_secret_field(conn_rec, "password", secrets);

    let conn_info = redis::ConnectionInfo {
        addr: redis::ConnectionAddr::Tcp(host, port),
        redis: redis::RedisConnectionInfo {
            db: db_index as i64,
            username,
            password: password.as_ref().map(|z| z.as_str().to_string()),
            protocol: redis::ProtocolVersion::RESP2,
        },
    };

    let client = redis::Client::open(conn_info).map_err(|e| {
        RpcError::invalid_params(scrub_secrets(&format!("Redis config error: {e}"), secrets))
    })?;
    Ok((client, db_index, separator))
}

async fn connect_redis(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<(MultiplexedConnection, u8, String), RpcError> {
    let (client, db_index, separator) = build_redis_client(conn_rec, secrets)?;
    let conn = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.get_multiplexed_async_connection(),
    )
    .await
    .map_err(|_| RpcError::timeout("Redis connection timed out"))?
    .map_err(|e| {
        RpcError::internal(scrub_secrets(
            &format!("Redis connection failed: {e}"),
            secrets,
        ))
    })?;
    Ok((conn, db_index, separator))
}

pub async fn test_connection(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Value, RpcError> {
    let started = Instant::now();
    let (mut conn, db_index, _) = connect_redis(conn_rec, secrets).await?;
    let pong: String = redis::cmd("PING")
        .query_async(&mut conn)
        .await
        .map_err(|e| {
            RpcError::internal(scrub_secrets(&format!("Redis PING failed: {e}"), secrets))
        })?;
    let info: String = redis::cmd("INFO")
        .arg("server")
        .query_async(&mut conn)
        .await
        .unwrap_or_default();
    let version = info
        .lines()
        .find_map(|l| l.strip_prefix("redis_version:"))
        .map(|s| format!("Redis {}", s.trim()))
        .unwrap_or_else(|| "Redis".to_string());

    Ok(json!({
        "healthy": pong.eq_ignore_ascii_case("PONG"),
        "driver": "redis",
        "serverVersion": version,
        "dbIndex": db_index,
        "latencyMs": started.elapsed().as_millis() as u64,
    }))
}

/// Pure, cursor-SCAN-based key prefix tree grouping logic (testable without a live Redis server).
/// Groups keys under `prefix` by `separator` (default `:`), returning collapsible prefix folders
/// and leaf key nodes.
pub fn fold_redis_key_tree(
    keys: &[String],
    parent_prefix: &str,
    separator: &str,
    db_index: u8,
) -> Vec<SchemaNode> {
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    let mut leaves: BTreeSet<String> = BTreeSet::new();

    for key in keys {
        let rest = if parent_prefix.is_empty() {
            key.as_str()
        } else if let Some(stripped) = key.strip_prefix(parent_prefix) {
            stripped
        } else {
            continue;
        };

        if let Some(idx) = rest.find(separator) {
            let segment = &rest[..idx];
            if !segment.is_empty() {
                *folders.entry(segment.to_string()).or_insert(0) += 1;
                continue;
            }
        }
        leaves.insert(key.clone());
    }

    let parent_id = if parent_prefix.is_empty() {
        Some(format!("db:{db_index}"))
    } else {
        Some(format!("prefix:{db_index}:{parent_prefix}"))
    };

    let mut nodes = Vec::new();
    for (seg, count) in folders {
        let next_prefix = format!("{parent_prefix}{seg}{separator}");
        nodes.push(SchemaNode {
            id: format!("prefix:{db_index}:{next_prefix}"),
            name: format!("{seg}{separator} ({count})"),
            kind: "keyPrefix".to_string(),
            parent_id: parent_id.clone(),
            has_children: true,
            metadata: json!({
                "prefix": next_prefix,
                "keyCount": count,
                "dbIndex": db_index,
            }),
        });
    }
    for full_key in leaves {
        let short_name = full_key
            .strip_prefix(parent_prefix)
            .unwrap_or(&full_key)
            .to_string();
        nodes.push(SchemaNode {
            id: format!("key:{db_index}:{full_key}"),
            name: short_name,
            kind: "key".to_string(),
            parent_id: parent_id.clone(),
            has_children: false,
            metadata: json!({
                "fullKey": full_key,
                "dbIndex": db_index,
            }),
        });
    }
    nodes
}

/// Strictly uses bounded cursor `SCAN` (NEVER `KEYS *`!) to browse Redis databases and key trees.
pub async fn schema_tree(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    parent_node: Option<&str>,
) -> Result<Vec<SchemaNode>, RpcError> {
    let (mut conn, default_db, separator) = connect_redis(conn_rec, secrets).await?;

    match parent_node {
        None | Some("") => {
            // List logical databases 0..15 with keyspace counts when available from `INFO keyspace`.
            let info: String = redis::cmd("INFO")
                .arg("keyspace")
                .query_async(&mut conn)
                .await
                .unwrap_or_default();
            let mut db_counts: BTreeMap<u8, String> = BTreeMap::new();
            for line in info.lines() {
                if let Some(rest) = line.strip_prefix("db") {
                    if let Some((idx_str, stats)) = rest.split_once(':') {
                        if let Ok(idx) = idx_str.parse::<u8>() {
                            db_counts.insert(idx, stats.trim().to_string());
                        }
                    }
                }
            }
            let mut nodes = Vec::new();
            for db_idx in 0u8..16 {
                let stats = db_counts.get(&db_idx).cloned();
                if db_idx == default_db || stats.is_some() {
                    nodes.push(SchemaNode {
                        id: format!("db:{db_idx}"),
                        name: format!("db{db_idx}"),
                        kind: "database".to_string(),
                        parent_id: None,
                        has_children: true,
                        metadata: json!({ "dbIndex": db_idx, "keyspace": stats }),
                    });
                }
            }
            Ok(nodes)
        }
        Some(parent) if parent.starts_with("db:") || parent.starts_with("prefix:") => {
            let (db_idx, prefix) = if let Some(rest) = parent.strip_prefix("db:") {
                (rest.parse::<u8>().unwrap_or(default_db), String::new())
            } else {
                let rest = parent.strip_prefix("prefix:").unwrap_or("0:");
                let (idx_s, pref) = rest.split_once(':').unwrap_or(("0", ""));
                (idx_s.parse::<u8>().unwrap_or(default_db), pref.to_string())
            };

            let _: () = redis::cmd("SELECT")
                .arg(db_idx)
                .query_async(&mut conn)
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;

            // Bounded cursor SCAN (max 500 keys / 10 cursor iterations) — NEVER runs `KEYS *`!
            let match_pat = if prefix.is_empty() {
                "*".to_string()
            } else {
                format!("{prefix}*")
            };
            let mut cursor: u64 = 0;
            let mut collected: Vec<String> = Vec::new();
            for _ in 0..10 {
                let (next_cursor, batch): (u64, Vec<String>) = redis::cmd("SCAN")
                    .arg(cursor)
                    .arg("MATCH")
                    .arg(&match_pat)
                    .arg("COUNT")
                    .arg(100)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
                collected.extend(batch);
                cursor = next_cursor;
                if cursor == 0 || collected.len() >= 500 {
                    break;
                }
            }

            let mut nodes = fold_redis_key_tree(&collected, &prefix, &separator, db_idx);
            // Enrich leaf keys (up to 50) with TYPE, TTL, and estimated memory usage.
            for node in nodes.iter_mut().filter(|n| n.kind == "key").take(50) {
                if let Some(full_key) = node.metadata.get("fullKey").and_then(|v| v.as_str()) {
                    let key_type: String = redis::cmd("TYPE")
                        .arg(full_key)
                        .query_async(&mut conn)
                        .await
                        .unwrap_or_else(|_| "unknown".into());
                    let ttl: i64 = redis::cmd("TTL")
                        .arg(full_key)
                        .query_async(&mut conn)
                        .await
                        .unwrap_or(-2);
                    let mem: Option<u64> = redis::cmd("MEMORY")
                        .arg("USAGE")
                        .arg(full_key)
                        .query_async(&mut conn)
                        .await
                        .ok();
                    if let Some(obj) = node.metadata.as_object_mut() {
                        obj.insert("keyType".to_string(), json!(key_type));
                        obj.insert("ttlSecs".to_string(), json!(ttl));
                        obj.insert("memoryBytes".to_string(), json!(mem));
                    }
                }
            }
            Ok(nodes)
        }
        _ => Ok(Vec::new()),
    }
}

pub async fn execute(
    state: &SidecarState,
    execution_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    statement: &str,
    env_tier: EnvTier,
    max_rows: u32,
) -> Result<Value, RpcError> {
    let tokens = parse_redis_command(statement);
    if tokens.is_empty() {
        return Err(RpcError::invalid_params("Redis command must not be empty"));
    }
    let cmd_upper = tokens[0].to_ascii_uppercase();
    if cmd_upper == "KEYS" && env_tier.is_read_only_default() {
        return Err(RpcError::unauthorized(
            "Unbounded `KEYS` command is forbidden on Staging/Prod; use cursor `SCAN` instead",
        ));
    }

    let (mut conn, _, _) = connect_redis(conn_rec, secrets).await?;
    let mut cmd = redis::cmd(&cmd_upper);
    for arg in &tokens[1..] {
        cmd.arg(arg);
    }

    let val: redis::Value = cmd
        .query_async(&mut conn)
        .await
        .map_err(|e| RpcError::internal(scrub_secrets(&format!("Redis error: {e}"), secrets)))?;

    let (columns, rows) = redis_value_to_table(&cmd_upper, val);
    let cached = CachedResultSet {
        columns,
        total_hint: Some(rows.len() as u64),
        rows,
    };
    let initial_page = cached.slice_page(0, (max_rows as usize).clamp(1, 1000));
    state.store_execution(execution_id.to_string(), cached);

    Ok(json!({
        "executionId": execution_id,
        "affectedRows": 0,
        "initialPage": initial_page,
    }))
}

pub fn explain(statement: &str, env_tier: EnvTier) -> RenderIr {
    let tokens = parse_redis_command(statement);
    let classification = crate::classify::classify_redis(statement, env_tier);
    RenderIr::TreeJson {
        title: Some("Redis Command Analysis".to_string()),
        root: json!({
            "command": tokens.first().map(|s| s.to_ascii_uppercase()).unwrap_or_default(),
            "argsCount": tokens.len().saturating_sub(1),
            "risk": classification.risk,
            "reasons": classification.reasons,
            "unboundedKeysWarning": classification.unbounded_keys_warning,
            "recommendation": if classification.unbounded_keys_warning {
                "Replace KEYS with incremental cursor SCAN 0 MATCH <pattern> COUNT 100"
            } else {
                "Direct O(1)/cursor command dispatch"
            }
        }),
    }
}

fn redis_value_to_table(cmd: &str, val: redis::Value) -> (Vec<DataTableColumn>, Vec<Vec<Value>>) {
    match val {
        redis::Value::Array(items) => {
            if cmd == "HGETALL" && items.len().is_multiple_of(2) {
                let cols = vec![
                    DataTableColumn {
                        name: "field".into(),
                        data_type: "string".into(),
                        nullable: false,
                    },
                    DataTableColumn {
                        name: "value".into(),
                        data_type: "string".into(),
                        nullable: true,
                    },
                ];
                let mut rows = Vec::new();
                for pair in items.chunks(2) {
                    rows.push(vec![
                        redis_val_to_json(&pair[0]),
                        redis_val_to_json(&pair[1]),
                    ]);
                }
                return (cols, rows);
            }
            let cols = vec![
                DataTableColumn {
                    name: "index".into(),
                    data_type: "int".into(),
                    nullable: false,
                },
                DataTableColumn {
                    name: "value".into(),
                    data_type: "any".into(),
                    nullable: true,
                },
            ];
            let rows = items
                .into_iter()
                .enumerate()
                .map(|(i, item)| vec![json!(i), redis_val_to_json(&item)])
                .collect();
            (cols, rows)
        }
        other => (
            vec![DataTableColumn {
                name: "result".into(),
                data_type: "any".into(),
                nullable: true,
            }],
            vec![vec![redis_val_to_json(&other)]],
        ),
    }
}

fn redis_val_to_json(val: &redis::Value) -> Value {
    match val {
        redis::Value::Nil => Value::Null,
        redis::Value::Int(i) => json!(i),
        redis::Value::BulkString(b) => json!(String::from_utf8_lossy(b)),
        redis::Value::SimpleString(s) => json!(s),
        redis::Value::Okay => json!("OK"),
        redis::Value::Array(arr) => Value::Array(arr.iter().map(redis_val_to_json).collect()),
        other => json!(format!("{other:?}")),
    }
}
