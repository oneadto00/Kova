use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ConnectionRecord;
use kova_protocol::session::{DataTableColumn, DataTablePage, SchemaNode, TxOp};
use mysql_async::prelude::*;
use mysql_async::{Conn, OptsBuilder, Row, Value as MySqlValue};
use serde_json::{json, Value};

use crate::state::{CachedResultSet, SidecarState};
use crate::uri::{parse_ssh_tunnel, resolve_secret_field, scrub_secrets};

fn build_mysql_opts(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<OptsBuilder, RpcError> {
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
                .unwrap_or(3306) as u16
        });
    let user = conn_rec
        .config_redacted
        .get("username")
        .or_else(|| conn_rec.config_redacted.get("user"))
        .and_then(|v| v.as_str())
        .unwrap_or("root");
    let database = conn_rec
        .config_redacted
        .get("database")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let password = resolve_secret_field(conn_rec, "password", secrets);

    let mut opts = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(user))
        .db_name(database);
    if let Some(ref pw) = password {
        opts = opts.pass(Some(pw.as_str()));
    }
    Ok(opts)
}

async fn connect_mysql(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Conn, RpcError> {
    let opts = build_mysql_opts(conn_rec, secrets)?;
    tokio::time::timeout(std::time::Duration::from_secs(5), Conn::new(opts))
        .await
        .map_err(|_| RpcError::timeout("MySQL connection timed out"))?
        .map_err(|e| {
            RpcError::internal(scrub_secrets(
                &format!("MySQL connect failed: {e}"),
                secrets,
            ))
        })
}

async fn get_or_open_session(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Arc<tokio::sync::Mutex<Conn>>, RpcError> {
    let mut guard = state.mysql_sessions.lock().await;
    if let Some(existing) = guard.get(session_id) {
        return Ok(Arc::clone(existing));
    }
    let conn = connect_mysql(conn_rec, secrets).await?;
    let arc = Arc::new(tokio::sync::Mutex::new(conn));
    guard.insert(session_id.to_string(), Arc::clone(&arc));
    Ok(arc)
}

pub async fn test_connection(
    conn_rec: &ConnectionRecord,
    secrets: &BTreeMap<String, String>,
) -> Result<Value, RpcError> {
    let started = Instant::now();
    let mut conn = connect_mysql(conn_rec, secrets).await?;
    let version: Option<String> = conn.query_first("SELECT VERSION()").await.map_err(|e| {
        RpcError::internal(scrub_secrets(&format!("MySQL probe failed: {e}"), secrets))
    })?;
    let _ = conn.disconnect().await;
    Ok(json!({
        "healthy": true,
        "driver": "mysql",
        "serverVersion": version.unwrap_or_else(|| "MySQL".to_string()),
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
    let conn_arc = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let mut conn = conn_arc.lock().await;

    match parent_node {
        None | Some("") => {
            let dbs: Vec<String> = conn
                .query("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('information_schema','performance_schema','mysql','sys') ORDER BY SCHEMA_NAME")
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            Ok(dbs
                .into_iter()
                .map(|name| SchemaNode {
                    id: format!("db:{name}"),
                    name,
                    kind: "database".to_string(),
                    parent_id: None,
                    has_children: true,
                    metadata: json!({}),
                })
                .collect())
        }
        Some(parent) if parent.starts_with("db:") => {
            let db_name = parent.strip_prefix("db:").unwrap_or("");
            let rows: Vec<(String, String)> = conn
                .exec(
                    "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_TYPE, TABLE_NAME",
                    (db_name,),
                )
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            Ok(rows
                .into_iter()
                .map(|(name, ttype)| {
                    let kind = if ttype.to_ascii_uppercase().contains("VIEW") {
                        "view"
                    } else {
                        "table"
                    };
                    SchemaNode {
                        id: format!("table:{db_name}:{name}"),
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
            let (db_name, table) = rest.split_once(':').unwrap_or(("", rest));
            let rows: Vec<(String, String, String, Option<String>, String)> = conn
                .exec(
                    "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                    (db_name, table),
                )
                .await
                .map_err(|e| RpcError::internal(scrub_secrets(&e.to_string(), secrets)))?;
            Ok(rows
                .into_iter()
                .map(|(name, col_type, nullable, default_val, key)| SchemaNode {
                    id: format!("col:{db_name}:{table}:{name}"),
                    name,
                    kind: "column".to_string(),
                    parent_id: Some(parent.to_string()),
                    has_children: false,
                    metadata: json!({
                        "dataType": col_type,
                        "nullable": nullable.eq_ignore_ascii_case("YES"),
                        "primaryKey": key == "PRI",
                        "defaultValue": default_val,
                    }),
                })
                .collect())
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
    let conn_arc = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let mut conn = conn_arc.lock().await;
    let rows: Vec<Row> = conn.query(statement).await.map_err(|e| {
        RpcError::internal(scrub_secrets(&format!("MySQL query error: {e}"), secrets))
    })?;
    let affected = conn.affected_rows();

    if rows.is_empty() {
        return Ok(json!({
            "executionId": execution_id,
            "affectedRows": affected,
            "initialPage": null,
        }));
    }

    let columns: Vec<DataTableColumn> = rows[0]
        .columns_ref()
        .iter()
        .map(|c| DataTableColumn {
            name: c.name_str().into_owned(),
            data_type: format!("{:?}", c.column_type()),
            nullable: true,
        })
        .collect();

    let mut out_rows = Vec::with_capacity(rows.len());
    for row in rows {
        let vals = row.unwrap();
        out_rows.push(vals.into_iter().map(mysql_val_to_json).collect());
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
        "affectedRows": affected,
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
    let conn_arc = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let mut conn = conn_arc.lock().await;
    let trimmed = statement.trim();
    let sql = if trimmed.to_ascii_uppercase().starts_with("EXPLAIN") {
        trimmed.to_string()
    } else {
        format!("EXPLAIN {trimmed}")
    };
    let rows: Vec<Row> = conn.query(sql).await.map_err(|e| {
        RpcError::internal(scrub_secrets(
            &format!("MySQL EXPLAIN failed: {e}"),
            secrets,
        ))
    })?;

    let columns: Vec<DataTableColumn> = rows
        .first()
        .map(|r| {
            r.columns_ref()
                .iter()
                .map(|c| DataTableColumn {
                    name: c.name_str().into_owned(),
                    data_type: "text".into(),
                    nullable: true,
                })
                .collect()
        })
        .unwrap_or_default();

    let out_rows: Vec<Vec<Value>> = rows
        .into_iter()
        .map(|r| r.unwrap().into_iter().map(mysql_val_to_json).collect())
        .collect();

    Ok(RenderIr::DataTable {
        title: Some("MySQL EXPLAIN Plan".to_string()),
        page: DataTablePage {
            columns,
            total_hint: Some(out_rows.len() as u64),
            rows: out_rows,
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
    let conn_arc = get_or_open_session(state, session_id, conn_rec, secrets).await?;
    let mut conn = conn_arc.lock().await;
    let sql = match op {
        TxOp::Begin => "START TRANSACTION",
        TxOp::Commit => "COMMIT",
        TxOp::Rollback => "ROLLBACK",
    };
    conn.query_drop(sql).await.map_err(|e| {
        RpcError::conflict(scrub_secrets(&format!("MySQL {sql} failed: {e}"), secrets))
    })?;
    Ok(json!({ "ok": true, "op": op }))
}

fn mysql_val_to_json(val: MySqlValue) -> Value {
    match val {
        MySqlValue::NULL => Value::Null,
        MySqlValue::Int(i) => json!(i),
        MySqlValue::UInt(u) => json!(u),
        MySqlValue::Float(f) => json!(f),
        MySqlValue::Double(d) => json!(d),
        MySqlValue::Bytes(b) => json!(String::from_utf8_lossy(&b)),
        MySqlValue::Date(y, m, d, hh, mm, ss, _) => {
            json!(format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}"))
        }
        MySqlValue::Time(neg, days, h, m, s, _) => {
            let sign = if neg { "-" } else { "" };
            let total_h = days * 24 + h as u32;
            json!(format!("{sign}{total_h:02}:{m:02}:{s:02}"))
        }
    }
}
