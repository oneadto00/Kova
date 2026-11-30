mod classify;
mod mysql_engine;
mod pg_engine;
mod redis_engine;
mod sqlite_engine;
mod state;
mod uri;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use kova_protocol::manifest::{
    SidecarCancelParams, SidecarHealthResult, SidecarInitResult, SidecarInvokeParams,
};
use kova_protocol::rpc::{RpcError, RpcRequest, RpcResponse};
use kova_protocol::scope::ConnectionRecord;
use kova_protocol::security::RiskLevel;
use kova_protocol::session::TxOp;
use kova_protocol::KOVA_VERSION;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

use crate::classify::classify_statement;
use crate::state::SidecarState;
use crate::uri::{discover_local_candidates, parse_connection_uri, scrub_secrets};

const MODULE_ID: &str = "kova-db";

#[tokio::main]
async fn main() {
    let state = Arc::new(SidecarState::new());
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("kova-db-sidecar invalid JSON-RPC request: {err}");
                continue;
            }
        };

        let should_exit = req.method == "shutdown";
        let resp = handle_request(Arc::clone(&state), req).await;
        if let Err(err) = write_stdout_response(&resp) {
            eprintln!("kova-db-sidecar stdout write failed: {err}");
            break;
        }
        if should_exit {
            break;
        }
    }
}

fn write_stdout_response(resp: &RpcResponse) -> Result<(), String> {
    let encoded = serde_json::to_string(resp).map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    out.write_all(encoded.as_bytes())
        .and_then(|_| out.write_all(b"\n"))
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}

async fn handle_request(state: Arc<SidecarState>, req: RpcRequest) -> RpcResponse {
    match req.method.as_str() {
        "initialize" => {
            let init = SidecarInitResult {
                module_id: MODULE_ID.to_string(),
                version: KOVA_VERSION.to_string(),
                methods: vec![
                    "connection.test".into(),
                    "query.classify".into(),
                    "query.schema.tree".into(),
                    "query.execute".into(),
                    "query.fetch_page".into(),
                    "query.explain".into(),
                    "query.cancel".into(),
                    "query.tx".into(),
                    "db.parse_uri".into(),
                    "db.discover_local".into(),
                    "db.schema_symbols".into(),
                    "db.table_ddl".into(),
                    "mcp.db_schema_inspect".into(),
                    "mcp.db_query_readonly".into(),
                    "mcp.db_explain".into(),
                ],
            };
            RpcResponse::ok(req.id, serde_json::to_value(init).unwrap())
        }
        "health" => {
            let health = SidecarHealthResult {
                healthy: true,
                details: Some(format!(
                    "pid={} drivers=sqlite,postgres,mysql,redis",
                    std::process::id()
                )),
            };
            RpcResponse::ok(req.id, serde_json::to_value(health).unwrap())
        }
        "shutdown" => RpcResponse::ok(req.id, json!({ "ok": true })),
        "stream.cancel" => {
            let _cancel: Result<SidecarCancelParams, _> = serde_json::from_value(req.params);
            RpcResponse::ok(req.id, json!({ "cancelled": true }))
        }
        "invoke" => match serde_json::from_value::<SidecarInvokeParams>(req.params) {
            Ok(inv) => match dispatch_invoke(&state, inv).await {
                Ok(val) => RpcResponse::ok(req.id, val),
                Err(err) => RpcResponse::err(req.id, err),
            },
            Err(e) => RpcResponse::err(
                req.id,
                RpcError::invalid_params(format!("invalid invoke params: {e}")),
            ),
        },
        other => RpcResponse::err(
            req.id,
            RpcError::not_found(format!("unknown sidecar RPC method `{other}`")),
        ),
    }
}

async fn dispatch_invoke(
    state: &SidecarState,
    inv: SidecarInvokeParams,
) -> Result<Value, RpcError> {
    let p = &inv.params;
    let secrets = extract_secrets(p);

    let res = match inv.method.as_str() {
        "connection.test" => {
            let conn = extract_connection(p)?;
            match conn.driver.as_str() {
                "sqlite" => sqlite_engine::test_connection(&conn),
                "postgres" => pg_engine::test_connection(&conn, &secrets).await,
                "mysql" => mysql_engine::test_connection(&conn, &secrets).await,
                "redis" => redis_engine::test_connection(&conn, &secrets).await,
                other => Err(RpcError::invalid_params(format!(
                    "unsupported driver `{other}`"
                ))),
            }
        }
        "query.classify" => {
            let stmt = p.get("statement").and_then(|v| v.as_str()).unwrap_or("");
            let driver = p.get("driver").and_then(|v| v.as_str()).unwrap_or("sql");
            let c = classify_statement(driver, stmt, inv.env_tier);
            Ok(serde_json::to_value(c).unwrap())
        }
        "query.schema.tree" => {
            let conn = extract_connection(p)?;
            let session_id = p
                .get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let parent = p.get("parentNode").and_then(|v| v.as_str());
            let nodes = match conn.driver.as_str() {
                "sqlite" => sqlite_engine::schema_tree(state, session_id, &conn, parent)?,
                "postgres" => {
                    pg_engine::schema_tree(state, session_id, &conn, &secrets, parent).await?
                }
                "mysql" => {
                    mysql_engine::schema_tree(state, session_id, &conn, &secrets, parent).await?
                }
                "redis" => redis_engine::schema_tree(&conn, &secrets, parent).await?,
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unsupported driver `{other}`"
                    )))
                }
            };
            Ok(json!({ "nodes": nodes }))
        }
        "query.execute" => {
            let conn = extract_connection(p)?;
            let execution_id = p
                .get("executionId")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("qex-{}", Uuid::new_v4().simple()));
            let session_id = p
                .get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let statement = p
                .get("statement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `statement`"))?;
            let params: Vec<Value> = p
                .get("params")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let max_rows = p
                .get("opts")
                .and_then(|o| o.get("maxRows"))
                .and_then(|v| v.as_u64())
                .unwrap_or(200) as u32;

            match conn.driver.as_str() {
                "sqlite" => sqlite_engine::execute(
                    state,
                    &execution_id,
                    session_id,
                    &conn,
                    statement,
                    &params,
                    max_rows,
                ),
                "postgres" => {
                    pg_engine::execute(
                        state,
                        &execution_id,
                        session_id,
                        &conn,
                        &secrets,
                        statement,
                        max_rows,
                    )
                    .await
                }
                "mysql" => {
                    mysql_engine::execute(
                        state,
                        &execution_id,
                        session_id,
                        &conn,
                        &secrets,
                        statement,
                        max_rows,
                    )
                    .await
                }
                "redis" => {
                    redis_engine::execute(
                        state,
                        &execution_id,
                        &conn,
                        &secrets,
                        statement,
                        inv.env_tier,
                        max_rows,
                    )
                    .await
                }
                other => Err(RpcError::invalid_params(format!(
                    "unsupported driver `{other}`"
                ))),
            }
        }
        "query.fetch_page" => {
            let execution_id = p
                .get("executionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `executionId`"))?;
            let cursor = p.get("cursor").and_then(|v| v.as_str());
            let page_size = p.get("pageSize").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
            let page = state.fetch_page(execution_id, cursor, page_size)?;
            Ok(serde_json::to_value(page).unwrap())
        }
        "query.explain" => {
            let conn = extract_connection(p)?;
            let session_id = p
                .get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let statement = p
                .get("statement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `statement`"))?;
            let ir = match conn.driver.as_str() {
                "sqlite" => sqlite_engine::explain(state, session_id, &conn, statement)?,
                "postgres" => {
                    pg_engine::explain(state, session_id, &conn, &secrets, statement).await?
                }
                "mysql" => {
                    mysql_engine::explain(state, session_id, &conn, &secrets, statement).await?
                }
                "redis" => redis_engine::explain(statement, inv.env_tier),
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unsupported driver `{other}`"
                    )))
                }
            };
            Ok(serde_json::to_value(ir).unwrap())
        }
        "query.cancel" => {
            let execution_id = p
                .get("executionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `executionId`"))?;
            let cancelled = state.cancel_execution(execution_id).await;
            Ok(json!({ "cancelled": cancelled }))
        }
        "query.tx" => {
            let conn = extract_connection(p)?;
            let session_id = p
                .get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let op: TxOp = serde_json::from_value(
                p.get("op")
                    .cloned()
                    .ok_or_else(|| RpcError::invalid_params("missing `op`"))?,
            )
            .map_err(|e| RpcError::invalid_params(format!("invalid TxOp: {e}")))?;
            match conn.driver.as_str() {
                "sqlite" => sqlite_engine::tx(state, session_id, &conn, op),
                "postgres" => pg_engine::tx(state, session_id, &conn, &secrets, op).await,
                "mysql" => mysql_engine::tx(state, session_id, &conn, &secrets, op).await,
                "redis" => Err(RpcError::invalid_params(
                    "Redis driver does not support SQL explicit transactions",
                )),
                other => Err(RpcError::invalid_params(format!(
                    "unsupported driver `{other}`"
                ))),
            }
        }
        "db.parse_uri" => {
            let uri_str = p
                .get("uri")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `uri`"))?;
            let hint = p.get("secretKeyName").and_then(|v| v.as_str());
            let parsed = parse_connection_uri(uri_str, hint)?;
            Ok(serde_json::to_value(parsed).unwrap())
        }
        "db.discover_local" => {
            let ws_root = p
                .get("_host")
                .and_then(|h| h.get("workspaceRoot"))
                .and_then(|v| v.as_str())
                .or_else(|| p.get("path").and_then(|v| v.as_str()))
                .ok_or_else(|| {
                    RpcError::invalid_params(
                        "workspaceRoot or `path` is required for local DB discovery",
                    )
                })?;
            let candidates = discover_local_candidates(Path::new(ws_root));
            Ok(json!({ "candidates": candidates }))
        }
        "db.schema_symbols" => {
            let conn = extract_connection(p)?;
            match conn.driver.as_str() {
                "sqlite" => sqlite_engine::schema_symbols(&conn),
                other => {
                    let nodes = match other {
                        "postgres" => {
                            pg_engine::schema_tree(state, "symbols", &conn, &secrets, None).await?
                        }
                        "mysql" => {
                            mysql_engine::schema_tree(state, "symbols", &conn, &secrets, None)
                                .await?
                        }
                        "redis" => redis_engine::schema_tree(&conn, &secrets, None).await?,
                        _ => Vec::new(),
                    };
                    Ok(json!({ "driver": other, "nodes": nodes }))
                }
            }
        }
        "db.table_ddl" => {
            let conn = extract_connection(p)?;
            let table = p
                .get("table")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `table`"))?;
            match conn.driver.as_str() {
                "sqlite" => sqlite_engine::table_ddl(&conn, table),
                other => Err(RpcError::invalid_params(format!(
                    "table DDL helper currently implemented directly for sqlite (got `{other}`; use `SHOW CREATE TABLE` or schema tree)"
                ))),
            }
        }
        // --- Strictly Read-Only MCP Tools ---
        "mcp.db_schema_inspect" => {
            let conn = extract_connection(p)?;
            let parent = p.get("parentNode").and_then(|v| v.as_str());
            let sid = format!("mcp-schema-{}", conn.id);
            let nodes = match conn.driver.as_str() {
                "sqlite" => sqlite_engine::schema_tree(state, &sid, &conn, parent)?,
                "postgres" => pg_engine::schema_tree(state, &sid, &conn, &secrets, parent).await?,
                "mysql" => mysql_engine::schema_tree(state, &sid, &conn, &secrets, parent).await?,
                "redis" => redis_engine::schema_tree(&conn, &secrets, parent).await?,
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unsupported driver `{other}`"
                    )))
                }
            };
            Ok(json!({
                "connectionId": conn.id,
                "driver": conn.driver,
                "envTier": conn.env_tier,
                "nodes": nodes,
            }))
        }
        "mcp.db_query_readonly" => {
            let conn = extract_connection(p)?;
            let statement = p
                .get("statement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `statement`"))?;
            let classification = classify_statement(&conn.driver, statement, conn.env_tier);
            if classification.risk != RiskLevel::Read {
                return Err(RpcError::unauthorized(format!(
                    "mcp db_query_readonly strictly refuses {:?} statement: {}",
                    classification.risk,
                    classification.reasons.join("; ")
                )));
            }
            let max_rows = p
                .get("maxRows")
                .and_then(|v| v.as_u64())
                .unwrap_or(50)
                .clamp(1, 200) as u32;
            let exec_id = format!("mcp-qex-{}", Uuid::new_v4().simple());
            let sid = format!("mcp-ro-{}", conn.id);
            match conn.driver.as_str() {
                "sqlite" => {
                    sqlite_engine::execute(state, &exec_id, &sid, &conn, statement, &[], max_rows)
                }
                "postgres" => {
                    pg_engine::execute(state, &exec_id, &sid, &conn, &secrets, statement, max_rows)
                        .await
                }
                "mysql" => {
                    mysql_engine::execute(
                        state, &exec_id, &sid, &conn, &secrets, statement, max_rows,
                    )
                    .await
                }
                "redis" => {
                    redis_engine::execute(
                        state,
                        &exec_id,
                        &conn,
                        &secrets,
                        statement,
                        conn.env_tier,
                        max_rows,
                    )
                    .await
                }
                other => Err(RpcError::invalid_params(format!(
                    "unsupported driver `{other}`"
                ))),
            }
        }
        "mcp.db_explain" => {
            let conn = extract_connection(p)?;
            let statement = p
                .get("statement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `statement`"))?;
            let classification = classify_statement(&conn.driver, statement, conn.env_tier);
            if classification.risk != RiskLevel::Read {
                return Err(RpcError::unauthorized(
                    "mcp db_explain refuses EXPLAIN ANALYZE on mutating/destructive statements",
                ));
            }
            let sid = format!("mcp-explain-{}", conn.id);
            let ir = match conn.driver.as_str() {
                "sqlite" => sqlite_engine::explain(state, &sid, &conn, statement)?,
                "postgres" => pg_engine::explain(state, &sid, &conn, &secrets, statement).await?,
                "mysql" => mysql_engine::explain(state, &sid, &conn, &secrets, statement).await?,
                "redis" => redis_engine::explain(statement, conn.env_tier),
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unsupported driver `{other}`"
                    )))
                }
            };
            Ok(serde_json::to_value(ir).unwrap())
        }
        other => Err(RpcError::not_found(format!(
            "unknown kova-db invoke method `{other}`"
        ))),
    };

    res.map_err(|mut err| {
        err.message = scrub_secrets(&err.message, &secrets);
        err
    })
}

fn extract_connection(params: &Value) -> Result<ConnectionRecord, RpcError> {
    let val = params
        .get("connection")
        .cloned()
        .ok_or_else(|| RpcError::invalid_params("missing `connection` payload"))?;
    serde_json::from_value(val)
        .map_err(|e| RpcError::invalid_params(format!("invalid ConnectionRecord: {e}")))
}

fn extract_secrets(params: &Value) -> BTreeMap<String, String> {
    params
        .get("secrets")
        .and_then(|v| serde_json::from_value::<BTreeMap<String, String>>(v.clone()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::{classify_redis, classify_sql, parse_redis_command};
    use crate::redis_engine::fold_redis_key_tree;
    use crate::uri::parse_ssh_tunnel;
    use kova_protocol::scope::{ConnectionHealth, EnvTier};

    #[test]
    fn sql_risk_classifier_catches_no_where_destructive_and_cte_writes() {
        assert_eq!(classify_sql("SELECT * FROM users").risk, RiskLevel::Read);
        assert_eq!(
            classify_sql("/* comment */ WITH active AS (SELECT * FROM users) SELECT * FROM active")
                .risk,
            RiskLevel::Read
        );
        assert_eq!(
            classify_sql("UPDATE users SET active = 0 WHERE id = 42").risk,
            RiskLevel::Mutate
        );
        assert_eq!(
            classify_sql("UPDATE users SET active = 0").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("DELETE FROM audit_logs").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("DELETE FROM audit_logs WHERE 1 = 1").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("DELETE FROM audit_logs WHERE id = 7").risk,
            RiskLevel::Mutate
        );
        assert_eq!(
            classify_sql("DROP TABLE accounts").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("TRUNCATE TABLE sessions").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("-- sneaky\nSELECT 1; DROP TABLE users").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("WITH x AS (DELETE FROM items) SELECT 1").risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_sql("EXPLAIN SELECT * FROM users").risk,
            RiskLevel::Read
        );
        assert_eq!(
            classify_sql("EXPLAIN ANALYZE DELETE FROM users").risk,
            RiskLevel::Destructive
        );
    }

    #[test]
    fn redis_classifier_and_prefix_tree_grouping() {
        assert_eq!(
            classify_redis("GET user:100:profile", EnvTier::Prod).risk,
            RiskLevel::Read
        );
        assert_eq!(
            classify_redis("SCAN 0 MATCH session:* COUNT 100", EnvTier::Prod).risk,
            RiskLevel::Read
        );
        assert_eq!(
            classify_redis("SET \"my key\" \"hello world\"", EnvTier::Local).risk,
            RiskLevel::Mutate
        );
        assert_eq!(
            classify_redis("FLUSHALL", EnvTier::Local).risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_redis("FLUSHDB", EnvTier::Dev).risk,
            RiskLevel::Destructive
        );
        assert_eq!(
            classify_redis("DEL user:1", EnvTier::Local).risk,
            RiskLevel::Destructive
        );
        // KEYS * must be marked Destructive on Prod and warn on Local!
        let keys_prod = classify_redis("KEYS *", EnvTier::Prod);
        assert_eq!(keys_prod.risk, RiskLevel::Destructive);
        assert!(keys_prod.unbounded_keys_warning);

        assert_eq!(
            parse_redis_command("SET \"user name\" 'alice smith'"),
            vec!["SET", "user name", "alice smith"]
        );

        let keys = vec![
            "session:web:1".to_string(),
            "session:web:2".to_string(),
            "session:api:9".to_string(),
            "cache:home".to_string(),
            "standalone_flag".to_string(),
        ];
        let root_nodes = fold_redis_key_tree(&keys, "", ":", 0);
        assert!(root_nodes.iter().any(|n| n.kind == "keyPrefix"
            && n.metadata["prefix"] == "session:"
            && n.metadata["keyCount"] == 3));
        assert!(root_nodes.iter().any(|n| n.kind == "keyPrefix"
            && n.metadata["prefix"] == "cache:"
            && n.metadata["keyCount"] == 1));
        assert!(root_nodes
            .iter()
            .any(|n| n.kind == "key" && n.name == "standalone_flag"));

        let sub_nodes = fold_redis_key_tree(&keys, "session:", ":", 0);
        assert!(sub_nodes
            .iter()
            .any(|n| n.kind == "keyPrefix" && n.metadata["prefix"] == "session:web:"));
        assert!(sub_nodes
            .iter()
            .any(|n| n.kind == "keyPrefix" && n.metadata["prefix"] == "session:api:"));
    }

    #[test]
    fn connection_uri_parsing_redacts_password_and_validates_ssh_tunnel() {
        let pg = parse_connection_uri(
            "postgres://admin:PLAIN_PW_123@db.internal:5433/orders?sslmode=require",
            Some("pg_orders_pw"),
        )
        .unwrap();
        assert_eq!(pg.driver, "postgres");
        assert_eq!(pg.config["host"], "db.internal");
        assert_eq!(pg.config["port"], 5433);
        assert_eq!(pg.config["database"], "orders");
        assert_eq!(pg.config["tlsMode"], "require");
        assert_eq!(pg.config["password"], "${secret:pg_orders_pw}");
        assert!(!serde_json::to_string(&pg).unwrap().contains("PLAIN_PW_123"));

        let my = parse_connection_uri("mysql://root:MY_PW@127.0.0.1:3307/shop", None).unwrap();
        assert_eq!(my.driver, "mysql");
        assert_eq!(my.config["port"], 3307);
        assert!(!serde_json::to_string(&my).unwrap().contains("MY_PW"));

        let rd = parse_connection_uri("rediss://:REDIS_PW@cache.local:6380/3", None).unwrap();
        assert_eq!(rd.driver, "redis");
        assert_eq!(rd.config["dbIndex"], 3);
        assert_eq!(rd.config["tlsMode"], "require");
        assert!(!serde_json::to_string(&rd).unwrap().contains("REDIS_PW"));

        let sq = parse_connection_uri("sqlite:///tmp/local.db", None).unwrap();
        assert_eq!(sq.driver, "sqlite");
        assert_eq!(sq.config["path"], "/tmp/local.db");

        // Validate sshTunnel schema parsing
        let mut cfg = BTreeMap::new();
        cfg.insert(
            "sshTunnel".to_string(),
            json!({
                "host": "bastion.example.com",
                "port": 2222,
                "user": "ops",
                "authSecretRef": "${secret:ssh_bastion_key}"
            }),
        );
        let rec = ConnectionRecord {
            id: "c1".into(),
            name: "Tunnel PG".into(),
            driver: "postgres".into(),
            env_tier: EnvTier::Staging,
            health: ConnectionHealth::Unknown,
            config_redacted: cfg,
            secret_refs: vec!["ssh_bastion_key".into()],
            tags: Vec::new(),
            discovered_from: None,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
            created_at: 0,
            updated_at: 0,
        };
        let tunnel = parse_ssh_tunnel(&rec).unwrap().unwrap();
        assert_eq!(tunnel.host, "bastion.example.com");
        assert_eq!(tunnel.port, 2222);
    }

    #[test]
    fn local_db_discovery_never_leaks_dotenv_secret_values() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("compose.yaml"),
            "services:\n  pg:\n    image: postgres:16\n    ports:\n      - '5439:5432'\n  cache:\n    image: redis:7\n    ports:\n      - '6389:6379'\n",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join(".env"),
            "DATABASE_URL=postgres://dev:DOTENV_SECRET_XYZ@127.0.0.1:5439/appdb\n",
        )
        .unwrap();
        let sqlite_file = tmp.path().join("dev.sqlite3");
        let _ = rusqlite::Connection::open(&sqlite_file).unwrap();

        let candidates = discover_local_candidates(tmp.path());
        let dumped = serde_json::to_string(&candidates).unwrap();
        assert!(!dumped.contains("DOTENV_SECRET_XYZ"));
        assert!(candidates.iter().any(|c| c["driver"] == "postgres"));
        assert!(candidates.iter().any(|c| c["driver"] == "redis"));
        assert!(candidates.iter().any(|c| c["driver"] == "sqlite"));
    }

    #[tokio::test]
    async fn optional_live_external_database_smoke_tests() {
        let state = SidecarState::new();
        if let Ok(pg_url) = std::env::var("KOVA_TEST_POSTGRES_URL") {
            let parsed = parse_connection_uri(&pg_url, None).unwrap();
            let conn = ConnectionRecord {
                id: "live-pg".into(),
                name: "Live PG".into(),
                driver: "postgres".into(),
                env_tier: EnvTier::Local,
                health: ConnectionHealth::Unknown,
                config_redacted: parsed.config,
                secret_refs: Vec::new(),
                tags: Vec::new(),
                discovered_from: None,
                allow_prod_destructive: false,
                mcp_authorized_prod_read: false,
                created_at: 0,
                updated_at: 0,
            };
            let res = pg_engine::test_connection(&conn, &BTreeMap::new())
                .await
                .unwrap();
            assert_eq!(res["healthy"], true);
            let _ = pg_engine::schema_tree(&state, "live-pg", &conn, &BTreeMap::new(), None)
                .await
                .unwrap();
        }
        if let Ok(my_url) = std::env::var("KOVA_TEST_MYSQL_URL") {
            let parsed = parse_connection_uri(&my_url, None).unwrap();
            let conn = ConnectionRecord {
                id: "live-mysql".into(),
                name: "Live MySQL".into(),
                driver: "mysql".into(),
                env_tier: EnvTier::Local,
                health: ConnectionHealth::Unknown,
                config_redacted: parsed.config,
                secret_refs: Vec::new(),
                tags: Vec::new(),
                discovered_from: None,
                allow_prod_destructive: false,
                mcp_authorized_prod_read: false,
                created_at: 0,
                updated_at: 0,
            };
            let res = mysql_engine::test_connection(&conn, &BTreeMap::new())
                .await
                .unwrap();
            assert_eq!(res["healthy"], true);
        }
        if let Ok(rd_url) = std::env::var("KOVA_TEST_REDIS_URL") {
            let parsed = parse_connection_uri(&rd_url, None).unwrap();
            let conn = ConnectionRecord {
                id: "live-redis".into(),
                name: "Live Redis".into(),
                driver: "redis".into(),
                env_tier: EnvTier::Local,
                health: ConnectionHealth::Unknown,
                config_redacted: parsed.config,
                secret_refs: Vec::new(),
                tags: Vec::new(),
                discovered_from: None,
                allow_prod_destructive: false,
                mcp_authorized_prod_read: false,
                created_at: 0,
                updated_at: 0,
            };
            let res = redis_engine::test_connection(&conn, &BTreeMap::new())
                .await
                .unwrap();
            assert_eq!(res["healthy"], true);
        }
    }
}
