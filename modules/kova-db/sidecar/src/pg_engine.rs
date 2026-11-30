use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ConnectionRecord;
use kova_protocol::session::{DataTableColumn, DataTablePage, SchemaNode, TxOp};
use serde_json::{json, Value};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, NoTls, Row};

use crate::state::{CachedResultSet, CancelHandle, SidecarState};
use crate::uri::{parse_ssh_tunnel, resolve_secret_field, scrub_secrets};

fn build_pg_config(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Config, RpcError> {
    let tunnel = parse_ssh_tunnel(conn_rec)?;
    let host = if tunnel.as_ref().and_then(|t| t.local_forward_port).is_some() {
        "127.0.0.1"
    } else {
        conn_rec
            .config_redacted
            .get("host")
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1")
    };
    let port = tunnel
        .as_ref()
        .and_then(|t| t.local_forward_port)
        .unwrap_or_else(|| {
            conn_rec
                .config_redacted
                .get("port")
                .and_then(|v| v.as_u64())
                .unwrap_or(5432) as u16
        });
    let user = conn_rec
        .config_redacted
        .get("username")
        .or_else(|| conn_rec.config_redacted.get("user"))
        .and_then(|v| v.as_str())
        .unwrap_or("postgres");
    let database = conn_rec
        .config_redacted
        .get("database")
        .and_then(|v| v.as_str())
        .unwrap_or("postgres");
    let password = resolve_secret_field(conn_rec, "password", secrets);

    let mut cfg = Config::new();
    cfg.host(host)
        .port(port)
        .user(user)
        .dbname(database)
        .connect_timeout(std::time::Duration::from_secs(5));
    if let Some(ref pw) = password {
        cfg.password(pw.as_str());
    }
    Ok(cfg)
}

async fn connect_pg(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Arc<Client>, RpcError> {
    let cfg = build_pg_config(conn_rec, secrets)?;
    let (client, connection) = cfg.connect(NoTls).await.map_err(|e| {
        RpcError::internal(scrub_secrets(
            &format!("PostgreSQL connect failed: {e}"),
            secrets,
        ))
    })?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("kova-db-sidecar postgres connection closed: {err}");
        }
    });
    Ok(Arc::new(client))
}

async fn get_or_open_session(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Arc<Client>, RpcError> {
    let mut guard = state.pg_sessions.lock().await;
    if let Some(existing) = guard.get(session_id) {
        if !existing.is_closed() {
            return Ok(Arc::clone(existing));
        }
    }
    let client = connect_pg(conn_rec, secrets).await?;
    guard.insert(session_id.to_string(), Arc::clone(&client));
    Ok(client)
}

pub async fn test_connection(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Value, RpcError> {
    let started = Instant::now();
    let client = connect_pg(conn_rec, secrets).await?;
    let row = client
        .query_one("SELECT version()", &[])
        .await
        .map_err(|e| {
            RpcError::internal(scrub_secrets(
                &format!("PostgreSQL probe failed: {e}"),
                secrets,
            ))
        })?;
    let version: String = row.get(0);
    Ok(json!({
        "healthy": true,
        "driver": "postgres",
        "serverVersion": version,
        "latencyMs": started.elapsed().as_millis() as u64,
    }))
}

pub async fn schema_tree(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    parent_node: Option<&str>,
) -> Result<Vec<SchemaNode>, RpcError> {
    let client = get_or_open_session(state, session_id, conn_rec, secrets).await?;

    match parent_node {
        None | Some("") => {
            let rows = client
                .query(
                    "SELECT schema_name FROM information_schema.schemata \
                     WHERE schema_name NOT IN ('pg_catalog', 'information_schema', 'pg_toast') \
                     ORDER BY schema_name",
                    &[],
                )
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            Ok(rows
                .into_iter()
                .map(|r| {
                    let name: String = r.get(0);
                    SchemaNode {
                        id: format!("schema:{name}"),
                        name,
                        kind: "schema".to_string(),
                        parent_id: None,
                        has_children: true,
                        metadata: json!({}),
                    }
                })
                .collect())
        }
        Some(parent) if parent.starts_with("schema:") => {
            let schema = parent.strip_prefix("schema:").unwrap_or("public");
            let rows = client
                .query(
                    "SELECT table_name, table_type FROM information_schema.tables \
                     WHERE table_schema = $1 ORDER BY table_type, table_name",
                    &[&schema],
                )
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            Ok(rows
                .into_iter()
                .map(|r| {
                    let name: String = r.get(0);
                    let ttype: String = r.get(1);
                    let kind = if ttype.to_ascii_uppercase().contains("VIEW") {
                        "view"
                    } else {
                        "table"
                    };
                    SchemaNode {
                        id: format!("table:{schema}:{name}"),
                        name,
                        kind: kind.to_string(),
                        parent_id: Some(parent.to_string()),
                        has_children: true,
                        metadata: json!({ "tableType": ttype }),
                    }
                })
                .collect())
        }
        Some(parent) if parent.starts_with("table:") => {
            let rest = parent.strip_prefix("table:").unwrap_or("");
            let (schema, table) = rest.split_once(':').unwrap_or(("public", rest));
            let mut nodes = Vec::new();

            let col_rows = client
                .query(
                    "SELECT column_name, data_type, is_nullable, column_default \
                     FROM information_schema.columns \
                     WHERE table_schema = $1 AND table_name = $2 \
                     ORDER BY ordinal_position",
                    &[&schema, &table],
                )
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            for r in col_rows {
                let col_name: String = r.get(0);
                let data_type: String = r.get(1);
                let nullable: String = r.get(2);
                let default_val: Option<String> = r.get(3);
                nodes.push(SchemaNode {
                    id: format!("col:{schema}:{table}:{col_name}"),
                    name: col_name,
                    kind: "column".to_string(),
                    parent_id: Some(parent.to_string()),
                    has_children: false,
                    metadata: json!({
                        "dataType": data_type,
                        "nullable": nullable.eq_ignore_ascii_case("YES"),
                        "defaultValue": default_val,
                    }),
                });
            }

            if let Ok(idx_rows) = client
                .query(
                    "SELECT indexname, indexdef FROM pg_indexes \
                     WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname",
                    &[&schema, &table],
                )
                .await
            {
                for r in idx_rows {
                    let name: String = r.get(0);
                    let def: String = r.get(1);
                    nodes.push(SchemaNode {
                        id: format!("idx:{schema}:{table}:{name}"),
                        name,
                        kind: "index".to_string(),
                        parent_id: Some(parent.to_string()),
                        has_children: false,
                        metadata: json!({ "definition": def }),
                    });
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
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    statement: &str,
    max_rows: u32,
) -> Result<Value, RpcError> {
    let client = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    state.register_cancel(execution_id, CancelHandle::Postgres(client.cancel_token()));

    let res = execute_inner(state, execution_id, &client, statement, max_rows)
        .await
        .map_err(|e| RpcError::new(e.code, scrub_secrets(&e.message, secrets)));
    state.clear_cancel(execution_id);
    res
}

async fn execute_inner(
    state: &SidecarState,
    execution_id: &str,
    client: &Client,
    statement: &str,
    max_rows: u32,
) -> Result<Value, RpcError> {
    let trimmed = statement.trim();
    let upper = trimmed.to_ascii_uppercase();
    let returns_rows = upper.starts_with("SELECT")
        || upper.starts_with("WITH")
        || upper.starts_with("SHOW")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("VALUES")
        || upper.contains(" RETURNING ");

    if !returns_rows {
        let affected = client
            .execute(trimmed, &[])
            .await
            .map_err(|e| RpcError::internal(format!("PostgreSQL execute error: {e}")))?;
        return Ok(json!({
            "executionId": execution_id,
            "affectedRows": affected,
            "initialPage": null,
        }));
    }

    let rows = client
        .query(trimmed, &[])
        .await
        .map_err(|e| RpcError::internal(format!("PostgreSQL query error: {e}")))?;

    let columns: Vec<DataTableColumn> = rows
        .first()
        .map(|r| {
            r.columns()
                .iter()
                .map(|c| DataTableColumn {
                    name: c.name().to_string(),
                    data_type: c.type_().name().to_string(),
                    nullable: true,
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out_rows = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut r = Vec::with_capacity(row.len());
        for i in 0..row.len() {
            r.push(pg_cell_to_json(row, i));
        }
        out_rows.push(r);
    }

    let cached = CachedResultSet {
        columns,
        total_hint: Some(out_rows.len() as u64),
        rows: out_rows,
    };
    let initial_page = cached.slice_page(0, (max_rows as usize).clamp(1, 1000));
    state.store_execution(execution_id.to_string(), cached);

    Ok(json!({
        "executionId": execution_id,
        "affectedRows": 0,
        "initialPage": initial_page,
    }))
}

pub async fn explain(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    statement: &str,
) -> Result<RenderIr, RpcError> {
    let client = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let trimmed = statement.trim();
    let explain_sql = if trimmed.to_ascii_uppercase().starts_with("EXPLAIN") {
        trimmed.to_string()
    } else {
        format!("EXPLAIN (FORMAT JSON) {trimmed}")
    };
    let rows = client.query(&explain_sql, &[]).await.map_err(|e| {
        RpcError::internal(scrub_secrets(
            &format!("PostgreSQL EXPLAIN failed: {e}"),
            secrets,
        ))
    })?;
    if let Some(first) = rows.first() {
        if let Ok(plan_json) = first.try_get::<_, Value>(0) {
            return Ok(RenderIr::TreeJson {
                title: Some("PostgreSQL EXPLAIN Plan".to_string()),
                root: plan_json,
            });
        }
    }
    let text_rows: Vec<Vec<Value>> = rows.iter().map(|r| vec![pg_cell_to_json(r, 0)]).collect();
    Ok(RenderIr::DataTable {
        title: Some("PostgreSQL EXPLAIN Plan".to_string()),
        page: DataTablePage {
            columns: vec![DataTableColumn {
                name: "QUERY PLAN".into(),
                data_type: "text".into(),
                nullable: false,
            }],
            total_hint: Some(text_rows.len() as u64),
            rows: text_rows,
            next_cursor: None,
            truncated: false,
        },
        sortable: false,
        filterable: false,
    })
}

pub async fn tx(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
    op: TxOp,
) -> Result<Value, RpcError> {
    let client = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let sql = match op {
        TxOp::Begin => "BEGIN",
        TxOp::Commit => "COMMIT",
        TxOp::Rollback => "ROLLBACK",
    };
    client.batch_execute(sql).await.map_err(|e| {
        RpcError::conflict(scrub_secrets(
            &format!("PostgreSQL {sql} failed: {e}"),
            secrets,
        ))
    })?;
    Ok(json!({ "ok": true, "op": op }))
}

fn pg_cell_to_json(row: &Row, idx: usize) -> Value {
    let col_type = row.columns()[idx].type_();
    match *col_type {
        Type::BOOL => row
            .try_get::<_, Option<bool>>(idx)
            .ok()
            .flatten()
            .map(Value::Bool)
            .unwrap_or(Value::Null),
        Type::INT2 => row
            .try_get::<_, Option<i16>>(idx)
            .ok()
            .flatten()
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
        Type::INT4 => row
            .try_get::<_, Option<i32>>(idx)
            .ok()
            .flatten()
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
        Type::INT8 => row
            .try_get::<_, Option<i64>>(idx)
            .ok()
            .flatten()
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(idx)
            .ok()
            .flatten()
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(idx)
            .ok()
            .flatten()
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
        Type::JSON | Type::JSONB => row
            .try_get::<_, Option<Value>>(idx)
            .ok()
            .flatten()
            .unwrap_or(Value::Null),
        _ => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(Value::String)
            .unwrap_or(Value::Null),
    }
}
