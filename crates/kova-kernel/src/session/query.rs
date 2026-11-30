use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{ArtifactRecord, ConnectionRecord, EnvTier, ExecutionScope};
use kova_protocol::security::RiskLevel;
use kova_protocol::session::{
    DataTablePage, ExportFormat, QueryExecHandle, QueryExecReq, QuerySessionInfo, QuerySessionMode,
    SchemaNode, TxOp, TxState,
};
use kova_protocol::telemetry::KernelEvent;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::hub::artifact::ArtifactRegistry;
use crate::hub::connection::ConnectionRegistry;
use crate::platform::now_ms;
use crate::security::gate::{GateContext, GateDecision, SafetyGate};
use crate::security::SecurityEngine;
use crate::telemetry::TelemetryEngine;

/// Default page size injected into query executions to prevent memory exhaustion.
pub const DEFAULT_QUERY_MAX_ROWS: u32 = 200;
/// Default execution timeout (30 seconds).
pub const DEFAULT_QUERY_TIMEOUT_MS: u64 = 30_000;

/// Driver backend router implemented by P6 `ModuleHost` so P2 Query Sessions stay 100% domain-agnostic.
pub trait QueryDriverRouter: Send + Sync {
    fn invoke_driver<'a>(
        &'a self,
        driver_id: &'a str,
        method: &'a str,
        params: Value,
        env_tier: EnvTier,
        risk: RiskLevel,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>>;
}

struct LiveQuerySession {
    info: QuerySessionInfo,
    connection: ConnectionRecord,
}

struct ExecutionRecord {
    session_id: String,
    driver: String,
    env_tier: EnvTier,
    last_page: Option<DataTablePage>,
}

/// P2 Interactive Query Session engine coordinating environment locks, transactions,
/// pagination, cancellation, and artifact export across module-provided `queryDrivers`.
pub struct QuerySessionManager {
    kova_home: PathBuf,
    sessions: Mutex<HashMap<String, LiveQuerySession>>,
    executions: Mutex<HashMap<String, ExecutionRecord>>,
    connections: Arc<ConnectionRegistry>,
    artifacts: Arc<ArtifactRegistry>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
}

impl QuerySessionManager {
    pub fn new(
        kova_home: PathBuf,
        connections: Arc<ConnectionRegistry>,
        artifacts: Arc<ArtifactRegistry>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
    ) -> Self {
        Self {
            kova_home,
            sessions: Mutex::new(HashMap::new()),
            executions: Mutex::new(HashMap::new()),
            connections,
            artifacts,
            security,
            telemetry,
        }
    }

    /// Opens a governed query session bound to a registered `ConnectionRecord`.
    pub fn open(
        &self,
        caller: ClientKind,
        connection_id: &str,
        requested_mode: QuerySessionMode,
    ) -> Result<QuerySessionInfo, RpcError> {
        let conn = self.connections.get(connection_id)?.ok_or_else(|| {
            RpcError::not_found(format!("connection `{connection_id}` not found"))
        })?;

        // Enforce Prod read authorization for MCP agents at session open time.
        if caller == ClientKind::McpAgent
            && conn.env_tier == EnvTier::Prod
            && !conn.mcp_authorized_prod_read
        {
            return Err(RpcError::unauthorized(
                "mcp-agent is not authorized to open a query session against this prod connection",
            ));
        }

        // Protected tiers and MCP agents always start locked to ReadOnly.
        let effective_mode =
            if caller == ClientKind::McpAgent || conn.env_tier.is_read_only_default() {
                QuerySessionMode::ReadOnly
            } else {
                requested_mode
            };

        let info = QuerySessionInfo {
            session_id: format!("qs-{}", Uuid::new_v4().simple()),
            connection_id: conn.id.clone(),
            driver: conn.driver.clone(),
            env_tier: conn.env_tier,
            mode: effective_mode,
            tx_state: TxState::Idle,
            unlock_expires_at: None,
            created_at: now_ms(),
        };

        self.sessions.lock().unwrap().insert(
            info.session_id.clone(),
            LiveQuerySession {
                info: info.clone(),
                connection: conn,
            },
        );
        Ok(info)
    }

    /// Grants a time-limited `ReadWrite` unlock on `Staging` or `Prod` sessions for trusted local users.
    pub fn unlock(
        &self,
        caller: ClientKind,
        session_id: &str,
        ttl_secs: u64,
    ) -> Result<QuerySessionInfo, RpcError> {
        if !caller.can_decide_approvals() {
            return Err(RpcError::unauthorized(
                "mcp-agent is strictly forbidden from unlocking write access on query sessions",
            ));
        }
        let mut sessions = self.sessions.lock().unwrap();
        let sess = sessions.get_mut(session_id).ok_or_else(|| {
            RpcError::not_found(format!("query session `{session_id}` not found"))
        })?;

        let clamped_ttl = ttl_secs.clamp(30, 300);
        sess.info.mode = QuerySessionMode::ReadWrite;
        sess.info.unlock_expires_at = Some(now_ms() + clamped_ttl * 1000);
        Ok(sess.info.clone())
    }

    pub fn close(&self, session_id: &str) -> bool {
        self.sessions.lock().unwrap().remove(session_id).is_some()
    }

    pub fn get_session(&self, session_id: &str) -> Result<QuerySessionInfo, RpcError> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .map(|s| s.info.clone())
            .ok_or_else(|| RpcError::not_found(format!("query session `{session_id}` not found")))
    }

    /// Fetches hierarchical schema / object tree via the connection's module `queryDriver`.
    pub async fn schema_tree(
        &self,
        session_id: &str,
        parent_node: Option<&str>,
        router: &dyn QueryDriverRouter,
    ) -> Result<Vec<SchemaNode>, RpcError> {
        let (driver, conn, env_tier) = self.session_context(session_id)?;
        let resolved_secrets = self.resolve_connection_secrets(&conn)?;
        let res = router
            .invoke_driver(
                &driver,
                "query.schema.tree",
                json!({
                    "sessionId": session_id,
                    "connection": conn,
                    "secrets": resolved_secrets,
                    "parentNode": parent_node,
                }),
                env_tier,
                RiskLevel::Read,
            )
            .await
            .map_err(|e| self.redact_error(e))?;

        let nodes_val = res.get("nodes").cloned().unwrap_or(res);
        serde_json::from_value(nodes_val).map_err(|e| {
            RpcError::internal(format!("driver returned invalid SchemaNode list: {e}"))
        })
    }

    /// Executes a governed query statement through the SafetyGate and routes it to the registered driver.
    pub async fn execute(
        &self,
        caller: ClientKind,
        mut req: QueryExecReq,
        router: &dyn QueryDriverRouter,
    ) -> Result<QueryExecHandle, RpcError> {
        let started = Instant::now();
        let (driver, conn, info) = self.session_snapshot(&req.session_id)?;

        // Check if a temporary unlock expired.
        let session_unlocked = match (info.mode, info.unlock_expires_at) {
            (QuerySessionMode::ReadWrite, None) => !info.env_tier.is_read_only_default(),
            (QuerySessionMode::ReadWrite, Some(exp)) => now_ms() <= exp,
            (QuerySessionMode::ReadOnly, _) => false,
        };

        // Ask driver to classify statement risk if supported, combined with conservative default.
        let driver_risk = self
            .classify_statement_risk(&driver, &req.statement, info.env_tier, router)
            .await;
        let risk = driver_risk.max(conservative_statement_risk(&req.statement));

        // Respect session-level read_only_guard flag when caller explicitly requested read-only execution.
        if req.opts.read_only_guard
            && risk != RiskLevel::Read
            && info.env_tier.is_read_only_default()
        {
            return Err(RpcError::read_only_locked(format!(
                "statement classified as {:?} blocked by read-only guard on {:?} connection `{}`",
                risk, info.env_tier, conn.name
            )));
        }

        let target = format!("connection:{}", conn.id);
        let expected_digest = SafetyGate::compute_intent_digest(
            "query.execute",
            &target,
            info.env_tier,
            risk,
            Some(&req.statement),
        );
        let has_valid_approval = self
            .security
            .gate
            .verify_approval(req.approval_id.as_deref(), &expected_digest)?;

        let decision = self.security.gate.evaluate(&GateContext {
            caller,
            env_tier: info.env_tier,
            risk,
            session_unlocked,
            in_explicit_tx: info.tx_state == TxState::Active,
            allow_prod_destructive: conn.allow_prod_destructive,
            mcp_authorized_prod_read: conn.mcp_authorized_prod_read,
            has_valid_approval,
        });

        match decision {
            GateDecision::Allow => {}
            GateDecision::ReadOnlyLocked { reason } => {
                let _ = self.security.audit.record(
                    caller.as_str(),
                    caller,
                    ExecutionScope::global(),
                    "query.execute",
                    &target,
                    info.env_tier,
                    risk,
                    "blocked_read_only",
                    started.elapsed().as_millis() as u64,
                    None,
                    Some(&req.statement),
                );
                return Err(RpcError::read_only_locked(reason));
            }
            GateDecision::Deny { reason } => {
                let _ = self.security.audit.record(
                    caller.as_str(),
                    caller,
                    ExecutionScope::global(),
                    "query.execute",
                    &target,
                    info.env_tier,
                    risk,
                    "denied",
                    started.elapsed().as_millis() as u64,
                    None,
                    Some(&req.statement),
                );
                return Err(RpcError::unauthorized(reason));
            }
            GateDecision::RequireApproval { reason } => {
                let approval = self.security.gate.create_approval(
                    caller,
                    ExecutionScope::global(),
                    "query.execute",
                    &target,
                    info.env_tier,
                    risk,
                    &format!(
                        "Execute {:?} query on `{}` ({:?})",
                        risk, conn.name, info.env_tier
                    ),
                    Some(&req.statement),
                )?;
                self.telemetry.event_bus.emit(
                    ExecutionScope::global(),
                    KernelEvent::ApprovalCreated {
                        request: approval.clone(),
                    },
                );
                let _ = self.security.audit.record(
                    caller.as_str(),
                    caller,
                    ExecutionScope::global(),
                    "query.execute",
                    &target,
                    info.env_tier,
                    risk,
                    "awaiting_approval",
                    started.elapsed().as_millis() as u64,
                    None,
                    Some(&req.statement),
                );
                return Err(RpcError::approval_required(reason, approval.approval_id));
            }
        }

        // Inject default safety guardrails.
        let max_rows = req.opts.max_rows.unwrap_or(DEFAULT_QUERY_MAX_ROWS);
        let timeout_ms = req.opts.timeout_ms.unwrap_or(DEFAULT_QUERY_TIMEOUT_MS);
        req.opts.max_rows = Some(max_rows);
        req.opts.timeout_ms = Some(timeout_ms);

        let execution_id = format!("qex-{}", Uuid::new_v4().simple());
        let resolved_secrets = self.resolve_connection_secrets(&conn)?;

        let result_val = router
            .invoke_driver(
                &driver,
                "query.execute",
                json!({
                    "executionId": execution_id,
                    "sessionId": req.session_id,
                    "connection": conn,
                    "secrets": resolved_secrets,
                    "statement": req.statement,
                    "params": req.params,
                    "opts": req.opts,
                }),
                info.env_tier,
                risk,
            )
            .await
            .map_err(|e| self.redact_error(e))?;

        let redacted_val = self.security.redactor.redact_json(&result_val);
        let initial_page: Option<DataTablePage> = redacted_val
            .get("initialPage")
            .or_else(|| redacted_val.get("page"))
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let affected_rows = redacted_val.get("affectedRows").and_then(|v| v.as_u64());
        let driver_exec_id = redacted_val
            .get("executionId")
            .and_then(|v| v.as_str())
            .unwrap_or(&execution_id)
            .to_string();

        self.executions.lock().unwrap().insert(
            driver_exec_id.clone(),
            ExecutionRecord {
                session_id: req.session_id.clone(),
                driver,
                env_tier: info.env_tier,
                last_page: initial_page.clone(),
            },
        );

        let duration_ms = started.elapsed().as_millis() as u64;
        let _ = self.security.audit.record(
            caller.as_str(),
            caller,
            ExecutionScope::global(),
            "query.execute",
            &target,
            info.env_tier,
            risk,
            "ok",
            duration_ms,
            affected_rows,
            Some(&req.statement),
        );

        Ok(QueryExecHandle {
            execution_id: driver_exec_id,
            session_id: req.session_id,
            affected_rows,
            duration_ms,
            initial_page,
            approval_id: None,
        })
    }

    pub async fn explain(
        &self,
        session_id: &str,
        statement: &str,
        router: &dyn QueryDriverRouter,
    ) -> Result<RenderIr, RpcError> {
        let (driver, conn, env_tier) = self.session_context(session_id)?;
        let resolved_secrets = self.resolve_connection_secrets(&conn)?;
        let val = router
            .invoke_driver(
                &driver,
                "query.explain",
                json!({
                    "sessionId": session_id,
                    "connection": conn,
                    "secrets": resolved_secrets,
                    "statement": statement,
                }),
                env_tier,
                RiskLevel::Read,
            )
            .await
            .map_err(|e| self.redact_error(e))?;

        let redacted = self.security.redactor.redact_json(&val);
        if let Ok(ir) = serde_json::from_value::<RenderIr>(redacted.clone()) {
            return Ok(ir);
        }
        Ok(RenderIr::TreeJson {
            title: Some("Query Explain Plan".to_string()),
            root: redacted,
        })
    }

    pub async fn fetch_page(
        &self,
        execution_id: &str,
        cursor: Option<&str>,
        page_size: u32,
        router: &dyn QueryDriverRouter,
    ) -> Result<DataTablePage, RpcError> {
        let (session_id, driver, env_tier) = {
            let guard = self.executions.lock().unwrap();
            let rec = guard.get(execution_id).ok_or_else(|| {
                RpcError::not_found(format!("query execution `{execution_id}` not found"))
            })?;
            (rec.session_id.clone(), rec.driver.clone(), rec.env_tier)
        };

        let val = router
            .invoke_driver(
                &driver,
                "query.fetch_page",
                json!({
                    "executionId": execution_id,
                    "sessionId": session_id,
                    "cursor": cursor,
                    "pageSize": page_size.clamp(1, 1000),
                }),
                env_tier,
                RiskLevel::Read,
            )
            .await?;

        let redacted = self.security.redactor.redact_json(&val);
        let page: DataTablePage = serde_json::from_value(redacted).map_err(|e| {
            RpcError::internal(format!("driver returned invalid DataTablePage: {e}"))
        })?;

        if let Some(rec) = self.executions.lock().unwrap().get_mut(execution_id) {
            rec.last_page = Some(page.clone());
        }
        Ok(page)
    }

    pub async fn cancel(
        &self,
        execution_id: &str,
        router: &dyn QueryDriverRouter,
    ) -> Result<bool, RpcError> {
        let (driver, env_tier) = {
            let guard = self.executions.lock().unwrap();
            let Some(rec) = guard.get(execution_id) else {
                return Ok(false);
            };
            (rec.driver.clone(), rec.env_tier)
        };

        let val = router
            .invoke_driver(
                &driver,
                "query.cancel",
                json!({ "executionId": execution_id }),
                env_tier,
                RiskLevel::Read,
            )
            .await?;
        Ok(val
            .get("cancelled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true))
    }

    pub async fn tx(
        &self,
        caller: ClientKind,
        session_id: &str,
        op: TxOp,
        router: &dyn QueryDriverRouter,
    ) -> Result<TxState, RpcError> {
        if !caller.can_decide_approvals() {
            return Err(RpcError::unauthorized(
                "mcp-agent cannot manage mutating database transactions",
            ));
        }

        let (driver, conn, env_tier) = self.session_context(session_id)?;
        let resolved_secrets = self.resolve_connection_secrets(&conn)?;
        let tx_res = router
            .invoke_driver(
                &driver,
                "query.tx",
                json!({
                    "sessionId": session_id,
                    "connection": conn,
                    "secrets": resolved_secrets,
                    "op": op,
                }),
                env_tier,
                RiskLevel::Mutate,
            )
            .await;

        if let Err(err) = tx_res {
            if err.code != kova_protocol::rpc::RpcErrorCode::NotFound {
                return Err(self.redact_error(err));
            }
        }

        let new_state = match op {
            TxOp::Begin => TxState::Active,
            TxOp::Commit | TxOp::Rollback => TxState::Idle,
        };
        if let Some(sess) = self.sessions.lock().unwrap().get_mut(session_id) {
            sess.info.tx_state = new_state;
        }
        Ok(new_state)
    }

    pub fn export_artifact(
        &self,
        execution_id: &str,
        format: ExportFormat,
        target_path: Option<&Path>,
    ) -> Result<ArtifactRecord, RpcError> {
        let page = {
            let guard = self.executions.lock().unwrap();
            let rec = guard.get(execution_id).ok_or_else(|| {
                RpcError::not_found(format!("query execution `{execution_id}` not found"))
            })?;
            rec.last_page.clone().ok_or_else(|| {
                RpcError::conflict(format!(
                    "execution `{execution_id}` has no tabular rows to export"
                ))
            })?
        };

        let (ext, mime, body) = match format {
            ExportFormat::Csv => ("csv", "text/csv; charset=utf-8", render_csv(&page)),
            ExportFormat::Json => (
                "json",
                "application/json; charset=utf-8",
                serde_json::to_string_pretty(&page).unwrap_or_else(|_| "{}".into()),
            ),
            ExportFormat::Markdown => (
                "md",
                "text/markdown; charset=utf-8",
                render_markdown_table(&page),
            ),
            ExportFormat::Parquet => {
                return Err(RpcError::invalid_params(
                    "Parquet export must be delegated to a data module driver",
                ));
            }
        };

        let path = match target_path {
            Some(p) => p.to_path_buf(),
            None => {
                let dir = self.kova_home.join("exports");
                std::fs::create_dir_all(&dir)
                    .map_err(|e| RpcError::internal(format!("failed creating export dir: {e}")))?;
                dir.join(format!("{execution_id}.{ext}"))
            }
        };

        std::fs::write(&path, body.as_bytes())
            .map_err(|e| RpcError::internal(format!("export write failed: {e}")))?;

        let mut meta = BTreeMap::new();
        meta.insert("executionId".to_string(), json!(execution_id));
        meta.insert("format".to_string(), json!(format));
        self.artifacts.register(
            ExecutionScope::global(),
            "query-export",
            mime,
            &path,
            execution_id,
            meta,
        )
    }

    async fn classify_statement_risk(
        &self,
        driver: &str,
        statement: &str,
        env_tier: EnvTier,
        router: &dyn QueryDriverRouter,
    ) -> RiskLevel {
        match router
            .invoke_driver(
                driver,
                "query.classify",
                json!({ "driver": driver, "statement": statement }),
                env_tier,
                RiskLevel::Read,
            )
            .await
        {
            Ok(val) => val
                .get("risk")
                .and_then(|v| serde_json::from_value::<RiskLevel>(v.clone()).ok())
                .unwrap_or(RiskLevel::Read),
            Err(_) => RiskLevel::Read,
        }
    }

    pub fn resolve_connection_secrets(
        &self,
        conn: &ConnectionRecord,
    ) -> Result<BTreeMap<String, String>, RpcError> {
        let mut keys: Vec<String> = conn.secret_refs.clone();
        collect_secret_placeholders_from_map(&conn.config_redacted, &mut keys);
        let mut out = BTreeMap::new();
        for key in keys {
            if out.contains_key(&key) {
                continue;
            }
            if let Some(val) = self.security.vault.get(&key)? {
                out.insert(key, val.as_str().to_string());
            }
        }
        Ok(out)
    }

    fn redact_error(&self, mut err: RpcError) -> RpcError {
        err.message = self.security.redactor.redact(&err.message);
        if let Some(data) = err.data {
            err.data = Some(self.security.redactor.redact_json(&data));
        }
        err
    }

    fn session_context(
        &self,
        session_id: &str,
    ) -> Result<(String, ConnectionRecord, EnvTier), RpcError> {
        let guard = self.sessions.lock().unwrap();
        let sess = guard.get(session_id).ok_or_else(|| {
            RpcError::not_found(format!("query session `{session_id}` not found"))
        })?;
        Ok((
            sess.info.driver.clone(),
            sess.connection.clone(),
            sess.info.env_tier,
        ))
    }

    fn session_snapshot(
        &self,
        session_id: &str,
    ) -> Result<(String, ConnectionRecord, QuerySessionInfo), RpcError> {
        let guard = self.sessions.lock().unwrap();
        let sess = guard.get(session_id).ok_or_else(|| {
            RpcError::not_found(format!("query session `{session_id}` not found"))
        })?;
        Ok((
            sess.info.driver.clone(),
            sess.connection.clone(),
            sess.info.clone(),
        ))
    }
}

/// Conservative protocol-level risk classifier ensuring destructive or mutating directives
/// cannot slip past SafetyGate even if a third-party driver does not implement `query.classify`.
fn conservative_statement_risk(statement: &str) -> RiskLevel {
    let first_word = statement
        .trim_start_matches(|c: char| c.is_whitespace() || c == ';')
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    match first_word.as_str() {
        "DROP" | "TRUNCATE" | "FLUSHALL" | "FLUSHDB" | "PURGE" | "DESTROY" => {
            RiskLevel::Destructive
        }
        "DELETE" | "UPDATE" | "INSERT" | "REPLACE" | "ALTER" | "CREATE" | "GRANT" | "REVOKE"
        | "SET" | "DEL" | "HSET" | "HDEL" | "LPUSH" | "RPUSH" | "SADD" | "ZADD" | "EXPIRE"
        | "WRITE" | "PUT" => RiskLevel::Mutate,
        _ => RiskLevel::Read,
    }
}

fn render_csv(page: &DataTablePage) -> String {
    let mut out = String::new();
    let header: Vec<String> = page.columns.iter().map(|c| csv_escape(&c.name)).collect();
    out.push_str(&header.join(","));
    out.push('\n');
    for row in &page.rows {
        let cells: Vec<String> = row.iter().map(|v| csv_escape(&json_cell_text(v))).collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn render_markdown_table(page: &DataTablePage) -> String {
    let mut out = String::new();
    let headers: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
    out.push_str(&format!("| {} |\n", headers.join(" | ")));
    let seps: Vec<&str> = page.columns.iter().map(|_| "---").collect();
    out.push_str(&format!("| {} |\n", seps.join(" | ")));
    for row in &page.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|v| json_cell_text(v).replace('|', "\\|"))
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

fn json_cell_text(v: &Value) -> String {
    match v {
        Value::Null => "NULL".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn collect_secret_placeholders_from_map(
    map: &BTreeMap<String, Value>,
    out: &mut Vec<String>,
) {
    for v in map.values() {
        collect_secret_placeholders(v, out);
    }
}

fn collect_secret_placeholders(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(start) = rest.find("${secret:") {
                let after = &rest[start + 9..];
                if let Some(end) = after.find('}') {
                    let key = &after[..end];
                    if !key.is_empty() && !out.iter().any(|k| k == key) {
                        out.push(key.to_string());
                    }
                    rest = &after[end + 1..];
                } else {
                    break;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_secret_placeholders(item, out);
            }
        }
        Value::Object(obj) => {
            for item in obj.values() {
                collect_secret_placeholders(item, out);
            }
        }
        _ => {}
    }
}
