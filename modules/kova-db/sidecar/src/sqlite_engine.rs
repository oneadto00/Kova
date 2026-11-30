use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ConnectionRecord;
use kova_protocol::session::{DataTableColumn, DataTablePage, SchemaNode, TxOp};
use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::classify::split_sql_statements;
use crate::state::{CachedResultSet, CancelHandle, SidecarState};

const MAX_CACHED_ROWS: usize = 10_000;

fn extract_sqlite_path(conn: &ConnectionRecord) -> Result<String, RpcError> {
    conn.config_redacted
        .get("path")
        .or_else(|| conn.config_redacted.get("database"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| RpcError::invalid_params("sqlite connection missing `config.path`"))
}

fn open_sqlite(conn: &ConnectionRecord) -> Result<Connection, RpcError> {
    let path = extract_sqlite_path(conn)?;
    let read_only = conn
        .config_redacted
        .get("readOnly")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let db = if path == ":memory:" {
        Connection::open_in_memory()
    } else if read_only {
        Connection::open_with_flags(
            Path::new(&path),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    } else {
        Connection::open(Path::new(&path))
    }
    .map_err(|e| RpcError::internal(format!("failed opening SQLite `{path}`: {e}")))?;

    let _ = db.busy_timeout(std::time::Duration::from_secs(5));
    Ok(db)
}

fn get_or_open_session_conn(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
) -> Result<Arc<Mutex<Connection>>, RpcError> {
    let mut guard = state.sqlite_sessions.lock().unwrap();
    if let Some(existing) = guard.get(session_id) {
        return Ok(Arc::clone(existing));
    }
    let db = open_sqlite(conn_rec)?;
    let arc = Arc::new(Mutex::new(db));
    guard.insert(session_id.to_string(), Arc::clone(&arc));
    Ok(arc)
}

pub fn test_connection(conn_rec: &ConnectionRecord) -> Result<Value, RpcError> {
    let started = Instant::now();
    let db = open_sqlite(conn_rec)?;
    let version: String = db
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .map_err(|e| RpcError::internal(format!("SQLite version probe failed: {e}")))?;
    let latency_ms = started.elapsed().as_millis() as u64;
    Ok(json!({
        "healthy": true,
        "driver": "sqlite",
        "serverVersion": format!("SQLite {version}"),
        "latencyMs": latency_ms,
        "path": extract_sqlite_path(conn_rec)?,
    }))
}

pub fn schema_tree(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    parent_node: Option<&str>,
) -> Result<Vec<SchemaNode>, RpcError> {
    let conn_arc = get_or_open_session_conn(state, session_id, conn_rec)?;
    let db = conn_arc.lock().unwrap();

    match parent_node {
        None | Some("") => {
            let mut stmt = db
                .prepare("PRAGMA database_list")
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let mut rows = stmt
                .query([])
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let mut nodes = Vec::new();
            while let Some(row) = rows.next().map_err(|e| RpcError::internal(e.to_string()))? {
                let name: String = row.get(1).unwrap_or_else(|_| "main".into());
                let file: String = row.get(2).unwrap_or_default();
                nodes.push(SchemaNode {
                    id: format!("db:{name}"),
                    name,
                    kind: "database".to_string(),
                    parent_id: None,
                    has_children: true,
                    metadata: json!({ "file": file }),
                });
            }
            if nodes.is_empty() {
                nodes.push(SchemaNode {
                    id: "db:main".to_string(),
                    name: "main".to_string(),
                    kind: "database".to_string(),
                    parent_id: None,
                    has_children: true,
                    metadata: json!({}),
                });
            }
            Ok(nodes)
        }
        Some(parent) if parent.starts_with("db:") => {
            let db_name = parent.strip_prefix("db:").unwrap_or("main");
            let sql = format!(
                "SELECT type, name, sql FROM \"{db_name}\".sqlite_master \
                 WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
                 ORDER BY type, name"
            );
            let mut stmt = db
                .prepare(&sql)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let mut rows = stmt
                .query([])
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let mut nodes = Vec::new();
            while let Some(row) = rows.next().map_err(|e| RpcError::internal(e.to_string()))? {
                let kind: String = row.get(0).unwrap_or_else(|_| "table".into());
                let name: String = row.get(1).unwrap_or_default();
                let ddl: Option<String> = row.get(2).ok();
                nodes.push(SchemaNode {
                    id: format!("table:{db_name}:{name}"),
                    name,
                    kind,
                    parent_id: Some(parent.to_string()),
                    has_children: true,
                    metadata: json!({ "ddl": ddl }),
                });
            }
            Ok(nodes)
        }
        Some(parent) if parent.starts_with("table:") => {
            let rest = parent.strip_prefix("table:").unwrap_or("");
            let (db_name, table_name) = rest.split_once(':').unwrap_or(("main", rest));
            let safe_db = quote_ident(db_name);
            let safe_tbl = quote_ident(table_name);

            let mut nodes = Vec::new();

            // 1. Columns via PRAGMA table_info
            let mut col_stmt = db
                .prepare(&format!("PRAGMA {safe_db}.table_info({safe_tbl})"))
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let mut col_rows = col_stmt
                .query([])
                .map_err(|e| RpcError::internal(e.to_string()))?;
            while let Some(row) = col_rows
                .next()
                .map_err(|e| RpcError::internal(e.to_string()))?
            {
                let name: String = row.get(1).unwrap_or_default();
                let col_type: String = row.get(2).unwrap_or_else(|_| "ANY".into());
                let not_null: i64 = row.get(3).unwrap_or(0);
                let default_val: Option<String> = row.get(4).ok();
                let pk: i64 = row.get(5).unwrap_or(0);
                nodes.push(SchemaNode {
                    id: format!("col:{db_name}:{table_name}:{name}"),
                    name,
                    kind: "column".to_string(),
                    parent_id: Some(parent.to_string()),
                    has_children: false,
                    metadata: json!({
                        "dataType": col_type,
                        "nullable": not_null == 0,
                        "primaryKey": pk > 0,
                        "defaultValue": default_val,
                    }),
                });
            }

            // 2. Indexes via PRAGMA index_list
            if let Ok(mut idx_stmt) =
                db.prepare(&format!("PRAGMA {safe_db}.index_list({safe_tbl})"))
            {
                if let Ok(mut idx_rows) = idx_stmt.query([]) {
                    while let Ok(Some(row)) = idx_rows.next() {
                        let name: String = row.get(1).unwrap_or_default();
                        let unique: i64 = row.get(2).unwrap_or(0);
                        let origin: String = row.get(3).unwrap_or_default();
                        nodes.push(SchemaNode {
                            id: format!("idx:{db_name}:{table_name}:{name}"),
                            name,
                            kind: "index".to_string(),
                            parent_id: Some(parent.to_string()),
                            has_children: false,
                            metadata: json!({ "unique": unique != 0, "origin": origin }),
                        });
                    }
                }
            }

            // 3. Foreign keys via PRAGMA foreign_key_list
            if let Ok(mut fk_stmt) =
                db.prepare(&format!("PRAGMA {safe_db}.foreign_key_list({safe_tbl})"))
            {
                if let Ok(mut fk_rows) = fk_stmt.query([]) {
                    while let Ok(Some(row)) = fk_rows.next() {
                        let id: i64 = row.get(0).unwrap_or(0);
                        let ref_table: String = row.get(2).unwrap_or_default();
                        let from_col: String = row.get(3).unwrap_or_default();
                        let to_col: String = row.get(4).unwrap_or_default();
                        nodes.push(SchemaNode {
                            id: format!("fk:{db_name}:{table_name}:{id}:{from_col}"),
                            name: format!("{from_col} -> {ref_table}.{to_col}"),
                            kind: "foreignKey".to_string(),
                            parent_id: Some(parent.to_string()),
                            has_children: false,
                            metadata: json!({
                                "fromColumn": from_col,
                                "refTable": ref_table,
                                "toColumn": to_col,
                            }),
                        });
                    }
                }
            }

            Ok(nodes)
        }
        _ => Ok(Vec::new()),
    }
}

pub fn execute(
    state: &SidecarState,
    execution_id: &str,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    statement: &str,
    params: &[Value],
    max_rows: u32,
) -> Result<Value, RpcError> {
    let conn_arc = get_or_open_session_conn(state, session_id, conn_rec)?;
    let db = conn_arc.lock().unwrap();

    // Register interrupt handle for live cancellation support.
    state.register_cancel(
        execution_id,
        CancelHandle::Sqlite(db.get_interrupt_handle()),
    );

    let exec_result = execute_inner(state, execution_id, &db, statement, params, max_rows);
    state.clear_cancel(execution_id);
    exec_result
}

fn execute_inner(
    state: &SidecarState,
    execution_id: &str,
    db: &Connection,
    statement: &str,
    params: &[Value],
    max_rows: u32,
) -> Result<Value, RpcError> {
    let stmts = split_sql_statements(statement);
    if stmts.is_empty() {
        return Err(RpcError::invalid_params("SQL statement must not be empty"));
    }

    // Execute any preceding statements in a multi-statement batch; return tabular result for the last.
    let mut total_affected: u64 = 0;
    for stmt_sql in &stmts[..stmts.len() - 1] {
        let changed = db
            .execute(stmt_sql, [])
            .map_err(|e| RpcError::internal(format!("SQLite execution error: {e}")))?;
        total_affected += changed as u64;
    }

    let last_sql = &stmts[stmts.len() - 1];
    let mut stmt = db
        .prepare(last_sql)
        .map_err(|e| RpcError::invalid_params(format!("SQLite syntax/prepare error: {e}")))?;

    let col_count = stmt.column_count();
    let rusqlite_params: Vec<rusqlite::types::Value> =
        params.iter().map(json_to_sqlite_val).collect();

    if col_count == 0 {
        let changed = stmt
            .execute(rusqlite::params_from_iter(rusqlite_params.iter()))
            .map_err(|e| RpcError::internal(format!("SQLite write error: {e}")))?;
        total_affected += changed as u64;
        return Ok(json!({
            "executionId": execution_id,
            "affectedRows": total_affected,
            "initialPage": null,
        }));
    }

    let columns: Vec<DataTableColumn> = (0..col_count)
        .map(|i| DataTableColumn {
            name: stmt.column_name(i).unwrap_or("col").to_string(),
            data_type: "any".to_string(),
            nullable: true,
        })
        .collect();

    let mut rows_cursor = stmt
        .query(rusqlite::params_from_iter(rusqlite_params.iter()))
        .map_err(|e| RpcError::internal(format!("SQLite query error: {e}")))?;

    let mut all_rows: Vec<Vec<Value>> = Vec::new();
    let mut hit_cache_cap = false;
    while let Some(row) = rows_cursor
        .next()
        .map_err(|e| RpcError::internal(format!("SQLite row fetch error: {e}")))?
    {
        if all_rows.len() >= MAX_CACHED_ROWS {
            hit_cache_cap = true;
            break;
        }
        let mut r = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let v = match row.get_ref(idx) {
                Ok(ValueRef::Null) => Value::Null,
                Ok(ValueRef::Integer(i)) => json!(i),
                Ok(ValueRef::Real(f)) => json!(f),
                Ok(ValueRef::Text(t)) => json!(String::from_utf8_lossy(t)),
                Ok(ValueRef::Blob(b)) => json!(format!("0x{}", hex_preview(b))),
                Err(_) => Value::Null,
            };
            r.push(v);
        }
        all_rows.push(r);
    }

    let total_hint = if hit_cache_cap {
        None
    } else {
        Some(all_rows.len() as u64)
    };
    let cached = CachedResultSet {
        columns,
        rows: all_rows,
        total_hint,
    };
    let page_size = (max_rows as usize).clamp(1, 1000);
    let initial_page: DataTablePage = cached.slice_page(0, page_size);
    state.store_execution(execution_id.to_string(), cached);

    Ok(json!({
        "executionId": execution_id,
        "affectedRows": total_affected,
        "initialPage": initial_page,
    }))
}

pub fn explain(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    statement: &str,
) -> Result<RenderIr, RpcError> {
    let conn_arc = get_or_open_session_conn(state, session_id, conn_rec)?;
    let db = conn_arc.lock().unwrap();
    let trimmed = statement.trim();
    let explain_sql = if trimmed.to_ascii_uppercase().starts_with("EXPLAIN") {
        trimmed.to_string()
    } else {
        format!("EXPLAIN QUERY PLAN {trimmed}")
    };

    let mut stmt = db
        .prepare(&explain_sql)
        .map_err(|e| RpcError::invalid_params(format!("SQLite EXPLAIN error: {e}")))?;
    let col_count = stmt.column_count();
    let columns: Vec<DataTableColumn> = (0..col_count)
        .map(|i| DataTableColumn {
            name: stmt.column_name(i).unwrap_or("col").to_string(),
            data_type: "text".to_string(),
            nullable: true,
        })
        .collect();

    let mut rows_cursor = stmt
        .query([])
        .map_err(|e| RpcError::internal(format!("SQLite EXPLAIN query failed: {e}")))?;
    let mut rows = Vec::new();
    while let Some(row) = rows_cursor
        .next()
        .map_err(|e| RpcError::internal(e.to_string()))?
    {
        let mut r = Vec::with_capacity(col_count);
        for i in 0..col_count {
            let v = match row.get_ref(i) {
                Ok(ValueRef::Null) => Value::Null,
                Ok(ValueRef::Integer(n)) => json!(n),
                Ok(ValueRef::Real(f)) => json!(f),
                Ok(ValueRef::Text(t)) => json!(String::from_utf8_lossy(t)),
                Ok(ValueRef::Blob(b)) => json!(hex_preview(b)),
                Err(_) => Value::Null,
            };
            r.push(v);
        }
        rows.push(r);
    }

    Ok(RenderIr::DataTable {
        title: Some("SQLite EXPLAIN QUERY PLAN".to_string()),
        page: DataTablePage {
            columns,
            total_hint: Some(rows.len() as u64),
            rows,
            next_cursor: None,
            truncated: false,
        },
        sortable: false,
        filterable: false,
    })
}

pub fn tx(
    state: &SidecarState,
    session_id: &str,
    conn_rec: &ConnectionRecord,
    op: TxOp,
) -> Result<Value, RpcError> {
    let conn_arc = get_or_open_session_conn(state, session_id, conn_rec)?;
    let db = conn_arc.lock().unwrap();
    let sql = match op {
        TxOp::Begin => "BEGIN TRANSACTION",
        TxOp::Commit => "COMMIT",
        TxOp::Rollback => "ROLLBACK",
    };
    db.execute_batch(sql)
        .map_err(|e| RpcError::conflict(format!("SQLite transaction `{sql}` failed: {e}")))?;
    Ok(json!({ "ok": true, "op": op }))
}

pub fn schema_symbols(conn_rec: &ConnectionRecord) -> Result<Value, RpcError> {
    let db = open_sqlite(conn_rec)?;
    let mut stmt = db
        .prepare("SELECT type, name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .map_err(|e| RpcError::internal(e.to_string()))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| RpcError::internal(e.to_string()))?;
    let mut tables = Vec::new();
    let mut views = Vec::new();
    let mut columns_by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();

    while let Some(row) = rows.next().map_err(|e| RpcError::internal(e.to_string()))? {
        let kind: String = row.get(0).unwrap_or_default();
        let name: String = row.get(1).unwrap_or_default();
        if kind == "view" {
            views.push(name.clone());
        } else {
            tables.push(name.clone());
        }
        let mut cols = Vec::new();
        if let Ok(mut cstmt) = db.prepare(&format!("PRAGMA table_info({})", quote_ident(&name))) {
            if let Ok(mut crows) = cstmt.query([]) {
                while let Ok(Some(crow)) = crows.next() {
                    if let Ok(cname) = crow.get::<_, String>(1) {
                        cols.push(cname);
                    }
                }
            }
        }
        columns_by_table.insert(name, cols);
    }

    Ok(json!({
        "driver": "sqlite",
        "tables": tables,
        "views": views,
        "columnsByTable": columns_by_table,
    }))
}

pub fn table_ddl(conn_rec: &ConnectionRecord, table: &str) -> Result<Value, RpcError> {
    let db = open_sqlite(conn_rec)?;
    let ddl: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type IN ('table','view') AND name = ?1",
            [table],
            |r| r.get(0),
        )
        .map_err(|e| RpcError::not_found(format!("table `{table}` not found: {e}")))?;
    Ok(json!({
        "table": table,
        "ddl": ddl.unwrap_or_default(),
    }))
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn json_to_sqlite_val(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else {
                rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

fn hex_preview(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let cap = bytes.len().min(64);
    let mut out = String::with_capacity(cap * 2 + 8);
    for &b in &bytes[..cap] {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    if bytes.len() > cap {
        out.push_str(&format!("...({} bytes)", bytes.len()));
    }
    out
}
