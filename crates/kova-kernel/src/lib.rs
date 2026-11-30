//! Kova v2 pure microkernel library implementing the 6 orthogonal primitives with zero domain hardcoding:
//! - P1 `dag`: unified DAG scheduler (`Service`, `Job/Pipeline`, `Check/TestRun`)
//! - P2 `session`: daemon-owned PTY + VT state machine + OMZ/p10k ZDOTDIR bootstrap & Query Session router
//! - P3 `hub`: Workspace/Worktree/Global scopes, Connection registry, Artifact registry & read-only HTTP bridge
//! - P4 `telemetry`: monotonic seq EventBus, bounded 8 MiB LogRing, DiagnosticBus & R1/R2/R3 RemediationEngine
//! - P5 `security`: Keychain/Vault + Redactor, Network/Toolchain prober, 4x3 SafetyGate, Approvals & AuditLog
//! - P6 `host`: 3-tier Module Host (L1 declarative, L2 QuickJS, L3 stdio Sidecar) & dynamic MCP routing

pub mod dag;
pub mod host;
pub mod hub;
pub mod platform;
pub mod security;
pub mod session;
pub mod storage;
pub mod telemetry;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use kova_ipc::IpcHandler;
use kova_protocol::dag::{CheckSpec, JobSpec, ServiceSpec};
use kova_protocol::mcp::{
    strip_ansi, truncate_json_value_budget, MCP_BUDGET_ACTION, MCP_BUDGET_DIAGNOSTICS,
    MCP_BUDGET_INSPECT, MCP_BUDGET_OVERVIEW, MCP_BUDGET_RUNTIME, MCP_BUDGET_TERMINAL,
};
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{ConnectionHealth, EnvTier, ExecutionScope};
use kova_protocol::security::RiskLevel;
use kova_protocol::session::{ExportFormat, PtyCreateReq, QueryExecReq, QuerySessionMode, TxOp};
use kova_protocol::telemetry::{EventEnvelope, KernelEvent};
use kova_protocol::KOVA_VERSION;
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};
use zeroize::Zeroizing;

use crate::dag::DagEngine;
use crate::host::ModuleHost;
use crate::hub::connection::ConnectionCreateInput;
use crate::hub::HubEngine;
use crate::platform::process::verify_and_reap_orphan;
use crate::platform::{host_os_arch, now_ms};
use crate::security::SecurityEngine;
use crate::session::SessionEngine;
use crate::storage::KernelStorage;
use crate::telemetry::remediation::RemediationCallbacks;
use crate::telemetry::TelemetryEngine;

/// Initialization configuration for `KovaKernel`.
#[derive(Debug, Clone)]
pub struct KernelConfig {
    pub kova_home: PathBuf,
    pub extra_module_dirs: Vec<PathBuf>,
}

impl KernelConfig {
    pub fn for_home(kova_home: PathBuf) -> Self {
        Self {
            kova_home,
            extra_module_dirs: Vec::new(),
        }
    }
}

/// Top-level facade combining all 6 orthogonal microkernel primitives and RPC dispatch.
pub struct KovaKernel {
    pub kova_home: PathBuf,
    pub started_at: u64,
    pub storage: Arc<KernelStorage>,
    pub security: Arc<SecurityEngine>,
    pub telemetry: Arc<TelemetryEngine>,
    pub hub: Arc<HubEngine>,
    pub dag: Arc<DagEngine>,
    pub session: Arc<SessionEngine>,
    pub host: Arc<ModuleHost>,
    shutdown_tx: watch::Sender<bool>,
}

impl KovaKernel {
    /// Boots the microkernel, initializes SQLite WAL & Vault, reconciles crash orphans,
    /// starts the read-only preview bridge, and discovers modules.
    pub async fn boot(config: KernelConfig) -> Result<Arc<Self>, RpcError> {
        crate::platform::ensure_private_dir(&config.kova_home)
            .map_err(|e| RpcError::internal(format!("failed initializing KOVA_HOME: {e}")))?;

        let db_path = config.kova_home.join("state.db");
        let storage = Arc::new(KernelStorage::open(&db_path)?);
        let security = Arc::new(SecurityEngine::new(
            &config.kova_home,
            Arc::clone(&storage),
        )?);
        let telemetry = Arc::new(TelemetryEngine::new(Arc::clone(&security)));
        let hub = Arc::new(
            HubEngine::new(
                Arc::clone(&storage),
                security.redactor.clone(),
                Arc::clone(&telemetry.event_bus),
            )
            .await?,
        );
        let dag = Arc::new(DagEngine::new(
            Arc::clone(&storage),
            Arc::clone(&security),
            Arc::clone(&telemetry),
            Arc::clone(&hub.artifacts),
        ));
        let session = Arc::new(SessionEngine::new(
            config.kova_home.clone(),
            Arc::clone(&hub.connections),
            Arc::clone(&hub.artifacts),
            Arc::clone(&security),
            Arc::clone(&telemetry),
        ));
        let host = Arc::new(ModuleHost::new(
            &config.kova_home,
            config.extra_module_dirs,
            Arc::clone(&storage),
            Arc::clone(&hub),
            Arc::clone(&dag.services),
            Arc::clone(&security),
            Arc::clone(&telemetry),
        )?);

        let (shutdown_tx, _) = watch::channel(false);

        let kernel = Arc::new(Self {
            kova_home: config.kova_home,
            started_at: now_ms(),
            storage,
            security,
            telemetry,
            hub,
            dag,
            session,
            host,
            shutdown_tx,
        });

        // Reconcile orphaned process leases left behind by a previous crashed daemon.
        let _reaped = kernel.reconcile_orphans().await;
        let _ = kernel.security.audit.prune_expired();

        Ok(kernel)
    }

    /// Returns a watch receiver triggered when `daemon.shutdown` RPC is invoked.
    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Reconciles persisted `process_leases` on startup, verifying process start time and exe
    /// before terminating any genuine Kova orphan.
    pub async fn reconcile_orphans(&self) -> usize {
        let leases = match self.storage.list_process_leases() {
            Ok(l) => l,
            Err(_) => return 0,
        };
        let mut reaped = 0usize;
        for lease in leases {
            if verify_and_reap_orphan(&lease).await {
                reaped += 1;
            }
            let _ = self.storage.remove_process_lease(lease.pid);
        }
        reaped
    }

    /// Gracefully stops all services in reverse DAG order, terminates PTYs & L3 sidecars,
    /// and closes watchers & the read-only HTTP bridge.
    pub async fn shutdown(&self) {
        self.telemetry
            .event_bus
            .emit(ExecutionScope::global(), KernelEvent::DaemonShuttingDown);
        self.dag.shutdown().await;
        self.session.shutdown();
        self.host.shutdown().await;
        self.hub.shutdown();
        let _ = self.shutdown_tx.send(true);
    }

    /// Unified RPC dispatcher shared by `kovad` IPC server and direct kernel integration tests.
    pub async fn dispatch_rpc(
        &self,
        caller: ClientKind,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let res = self.dispatch_rpc_inner(caller, method, params).await;
        match res {
            Ok(raw) => {
                // Guarantee zero plaintext secrets ever leak to external MCP clients.
                if caller == ClientKind::McpAgent {
                    Ok(self.security.redactor.redact_json(&raw))
                } else {
                    Ok(raw)
                }
            }
            Err(mut err) => {
                err.message = self.security.redactor.redact(&err.message);
                if let Some(data) = err.data {
                    err.data = Some(self.security.redactor.redact_json(&data));
                }
                Err(err)
            }
        }
    }

    async fn dispatch_rpc_inner(
        &self,
        caller: ClientKind,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method {
            // --- Daemon ---
            methods::DAEMON_STATUS => {
                let (os, arch) = host_os_arch();
                Ok(json!({
                    "version": KOVA_VERSION,
                    "pid": std::process::id(),
                    "os": os,
                    "arch": arch,
                    "kovaHome": self.kova_home.to_string_lossy(),
                    "startedAt": self.started_at,
                    "uptimeMs": now_ms().saturating_sub(self.started_at),
                    "eventSeq": self.telemetry.event_bus.current_seq(),
                    "previewBridgeAddr": self.hub.preview_bridge.addr().to_string(),
                    "vaultBackend": self.security.vault.backend_name(),
                    "workspaces": self.hub.workspaces.list_workspaces()?.len(),
                    "services": self.dag.services.list().len(),
                    "ptys": self.session.pty.list().len(),
                    "modules": self.host.list_modules().await.len(),
                }))
            }
            methods::DAEMON_SHUTDOWN => {
                if !caller.can_decide_approvals() {
                    return Err(RpcError::unauthorized(
                        "mcp-agent is not permitted to shut down kovad",
                    ));
                }
                let _ = self.shutdown_tx.send(true);
                Ok(json!({ "shuttingDown": true }))
            }

            // --- Workspaces & Worktrees ---
            methods::WORKSPACE_OPEN => {
                let path = req_str(&params, "path")?;
                let tags: Vec<String> = params
                    .get("tags")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let ws = self.hub.workspaces.open_workspace(Path::new(path), tags)?;
                let detections = self.host.detect_workspace(Path::new(&ws.root_path));
                Ok(json!({ "workspace": ws, "detections": detections }))
            }
            methods::WORKSPACE_LIST => Ok(json!({
                "workspaces": self.hub.workspaces.list_workspaces()?
            })),
            methods::WORKSPACE_REMOVE => {
                let id = req_str(&params, "id")?;
                let removed = self.hub.workspaces.remove_workspace(id)?;
                Ok(json!({ "removed": removed }))
            }
            methods::WORKSPACE_OVERVIEW => {
                let scope = parse_scope_opt(&params);
                Ok(self.build_overview(scope.as_ref()).await?)
            }
            methods::WORKTREE_ADD => {
                let project_id = req_str(&params, "projectId")?;
                let name = req_str(&params, "name")?;
                let branch = req_str(&params, "branch")?;
                let path = req_str(&params, "path")?;
                let wt =
                    self.hub
                        .workspaces
                        .add_worktree(project_id, name, branch, Path::new(path))?;
                Ok(serde_json::to_value(wt).unwrap())
            }
            methods::WORKTREE_LIST => {
                let project_id = params.get("projectId").and_then(|v| v.as_str());
                Ok(json!({
                    "worktrees": self.hub.workspaces.list_worktrees(project_id)?
                }))
            }
            methods::WORKTREE_REMOVE => {
                let id = req_str(&params, "id")?;
                Ok(json!({ "removed": self.hub.workspaces.remove_worktree(id)? }))
            }

            // --- Services ---
            methods::SERVICE_REGISTER => {
                let spec: ServiceSpec = serde_json::from_value(params)
                    .map_err(|e| RpcError::invalid_params(format!("invalid ServiceSpec: {e}")))?;
                let st = self.dag.services.register(spec)?;
                Ok(serde_json::to_value(st).unwrap())
            }
            methods::SERVICE_LIST => Ok(json!({ "services": self.dag.services.list() })),
            methods::SERVICE_UP => {
                let id = params.get("id").and_then(|v| v.as_str());
                let started = self.dag.services.up(id).await?;
                Ok(json!({ "services": started }))
            }
            methods::SERVICE_DOWN => {
                let id = params.get("id").and_then(|v| v.as_str());
                let stopped = self.dag.services.down(id).await?;
                Ok(json!({ "services": stopped }))
            }
            methods::SERVICE_LOGS => {
                let id = req_str(&params, "id")?;
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
                let clean = params
                    .get("stripAnsi")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let source = format!("service:{id}");
                let entries = self
                    .telemetry
                    .log_ring
                    .tail(None, Some(&source), limit, clean);
                Ok(json!({ "logs": entries }))
            }

            // --- Jobs / Pipelines ---
            methods::JOB_RUN => {
                let spec: JobSpec = serde_json::from_value(params)
                    .map_err(|e| RpcError::invalid_params(format!("invalid JobSpec: {e}")))?;
                let run = self.dag.jobs.run(spec).await?;
                Ok(serde_json::to_value(run).unwrap())
            }
            methods::JOB_STATUS => {
                let run_id = req_str(&params, "runId")?;
                let run =
                    self.dag.jobs.status(run_id).ok_or_else(|| {
                        RpcError::not_found(format!("job run `{run_id}` not found"))
                    })?;
                Ok(serde_json::to_value(run).unwrap())
            }
            methods::JOB_CANCEL => {
                let run_id = req_str(&params, "runId")?;
                Ok(json!({ "cancelled": self.dag.jobs.cancel(run_id) }))
            }
            methods::JOB_RETRY_STEP => {
                let run_id = req_str(&params, "runId")?;
                let step_id = req_str(&params, "stepId")?;
                let run = self.dag.jobs.retry_step(run_id, step_id).await?;
                Ok(serde_json::to_value(run).unwrap())
            }

            // --- Checks / TestRuns ---
            methods::CHECK_REGISTER => {
                let spec: CheckSpec = serde_json::from_value(params)
                    .map_err(|e| RpcError::invalid_params(format!("invalid CheckSpec: {e}")))?;
                self.dag.checks.register(spec.clone());
                Ok(serde_json::to_value(spec).unwrap())
            }
            methods::CHECK_LIST => Ok(json!({
                "checks": self.dag.checks.list_specs(),
                "reports": self.dag.checks.list_reports(),
            })),
            methods::CHECK_RUN => {
                let target = params.get("id").and_then(|v| v.as_str());
                let failed_only = params
                    .get("failedOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if let Some(id) = target {
                    let report = self.dag.checks.run(id, failed_only).await?;
                    Ok(json!({ "reports": [report] }))
                } else {
                    let specs = self.dag.checks.list_specs();
                    let mut reports = Vec::new();
                    for spec in specs {
                        reports.push(self.dag.checks.run_spec(&spec, failed_only).await?);
                    }
                    Ok(json!({ "reports": reports }))
                }
            }

            // --- PTY + VT ---
            methods::PTY_CREATE => {
                let req: PtyCreateReq = serde_json::from_value(params)
                    .map_err(|e| RpcError::invalid_params(format!("invalid PtyCreateReq: {e}")))?;
                let info = self.session.pty.create(req)?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::PTY_LIST => Ok(json!({ "sessions": self.session.pty.list() })),
            methods::PTY_WRITE => {
                let sid = req_str(&params, "sessionId")?;
                let data = req_str(&params, "data")?;
                self.session.pty.write(sid, data.as_bytes())?;
                Ok(json!({ "ok": true }))
            }
            methods::PTY_RESIZE => {
                let sid = req_str(&params, "sessionId")?;
                let cols = params
                    .get("cols")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| RpcError::invalid_params("missing cols"))?
                    as u16;
                let rows = params
                    .get("rows")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| RpcError::invalid_params("missing rows"))?
                    as u16;
                let info = self.session.pty.resize(sid, cols, rows)?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::PTY_SNAPSHOT => {
                let sid = req_str(&params, "sessionId")?;
                let snap = self.session.pty.snapshot(sid)?;
                Ok(serde_json::to_value(snap).unwrap())
            }
            methods::PTY_BLOCKS => {
                let sid = req_str(&params, "sessionId")?;
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                let blocks = self.session.pty.recent_blocks(sid, limit)?;
                Ok(json!({ "blocks": blocks }))
            }
            methods::PTY_CLOSE => {
                let sid = req_str(&params, "sessionId")?;
                Ok(json!({ "closed": self.session.pty.close(sid)? }))
            }

            // --- Query Sessions ---
            methods::QUERY_SESSION_OPEN => {
                let conn_id = req_str(&params, "connectionId")?;
                let mode: QuerySessionMode = params
                    .get("mode")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(QuerySessionMode::ReadOnly);
                let info = self.session.query.open(caller, conn_id, mode)?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::QUERY_SESSION_UNLOCK => {
                let sid = req_str(&params, "sessionId")?;
                let ttl = params
                    .get("ttlSecs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(300);
                let info = self.session.query.unlock(caller, sid, ttl)?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::QUERY_SESSION_CLOSE => {
                let sid = req_str(&params, "sessionId")?;
                Ok(json!({ "closed": self.session.query.close(sid) }))
            }
            methods::QUERY_SCHEMA_TREE => {
                let sid = req_str(&params, "sessionId")?;
                let parent = params.get("parentNode").and_then(|v| v.as_str());
                let nodes = self
                    .session
                    .query
                    .schema_tree(sid, parent, self.host.as_ref())
                    .await?;
                Ok(json!({ "nodes": nodes }))
            }
            methods::QUERY_EXECUTE => {
                let req: QueryExecReq = serde_json::from_value(params)
                    .map_err(|e| RpcError::invalid_params(format!("invalid QueryExecReq: {e}")))?;
                let handle = self
                    .session
                    .query
                    .execute(caller, req, self.host.as_ref())
                    .await?;
                Ok(serde_json::to_value(handle).unwrap())
            }
            methods::QUERY_EXPLAIN => {
                let sid = req_str(&params, "sessionId")?;
                let stmt = req_str(&params, "statement")?;
                let ir = self
                    .session
                    .query
                    .explain(sid, stmt, self.host.as_ref())
                    .await?;
                Ok(serde_json::to_value(ir).unwrap())
            }
            methods::QUERY_FETCH_PAGE => {
                let exec_id = req_str(&params, "executionId")?;
                let cursor = params.get("cursor").and_then(|v| v.as_str());
                let page_size = params
                    .get("pageSize")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(200) as u32;
                let page = self
                    .session
                    .query
                    .fetch_page(exec_id, cursor, page_size, self.host.as_ref())
                    .await?;
                Ok(serde_json::to_value(page).unwrap())
            }
            methods::QUERY_CANCEL => {
                let exec_id = req_str(&params, "executionId")?;
                let ok = self
                    .session
                    .query
                    .cancel(exec_id, self.host.as_ref())
                    .await?;
                Ok(json!({ "cancelled": ok }))
            }
            methods::QUERY_TX => {
                let sid = req_str(&params, "sessionId")?;
                let op: TxOp = serde_json::from_value(
                    params
                        .get("op")
                        .cloned()
                        .ok_or_else(|| RpcError::invalid_params("missing tx op"))?,
                )
                .map_err(|e| RpcError::invalid_params(format!("invalid TxOp: {e}")))?;
                let state = self
                    .session
                    .query
                    .tx(caller, sid, op, self.host.as_ref())
                    .await?;
                Ok(json!({ "txState": state }))
            }
            methods::QUERY_EXPORT_ARTIFACT => {
                let exec_id = req_str(&params, "executionId")?;
                let format: ExportFormat = serde_json::from_value(
                    params
                        .get("format")
                        .cloned()
                        .unwrap_or_else(|| json!("csv")),
                )
                .map_err(|e| RpcError::invalid_params(format!("invalid ExportFormat: {e}")))?;
                let target_path = params
                    .get("targetPath")
                    .and_then(|v| v.as_str())
                    .map(Path::new);
                let art = self
                    .session
                    .query
                    .export_artifact(exec_id, format, target_path)?;
                Ok(serde_json::to_value(art).unwrap())
            }

            // --- Connections ---
            methods::CONNECTION_LIST => Ok(json!({
                "connections": self.hub.connections.list()?
            })),
            methods::CONNECTION_ADD => {
                let name = req_str(&params, "name")?.to_string();
                let driver = req_str(&params, "driver")?.to_string();
                let env_tier: EnvTier = params
                    .get("envTier")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(EnvTier::Local);
                let config: BTreeMap<String, Value> = params
                    .get("config")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let secret_refs: Vec<String> = params
                    .get("secretRefs")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let tags: Vec<String> = params
                    .get("tags")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let id = params
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let discovered_from = params
                    .get("discoveredFrom")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let allow_prod_destructive = params
                    .get("allowProdDestructive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let mcp_authorized_prod_read = params
                    .get("mcpAuthorizedProdRead")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let conn = self.hub.connections.add(ConnectionCreateInput {
                    id,
                    name,
                    driver,
                    env_tier,
                    config,
                    secret_refs,
                    tags,
                    discovered_from,
                    allow_prod_destructive,
                    mcp_authorized_prod_read,
                })?;
                Ok(serde_json::to_value(conn).unwrap())
            }
            methods::CONNECTION_TEST => {
                let id = req_str(&params, "id")?;
                let conn =
                    self.hub.connections.get(id)?.ok_or_else(|| {
                        RpcError::not_found(format!("connection `{id}` not found"))
                    })?;
                let resolved_secrets = self.session.query.resolve_connection_secrets(&conn)?;
                let probe = crate::session::query::QueryDriverRouter::invoke_driver(
                    self.host.as_ref(),
                    &conn.driver,
                    "connection.test",
                    json!({ "connection": conn, "secrets": resolved_secrets }),
                    conn.env_tier,
                    RiskLevel::Read,
                )
                .await;
                let (healthy, details) = match probe {
                    Ok(val) => {
                        let clean = self.security.redactor.redact_json(&val);
                        (
                            clean
                                .get("healthy")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true),
                            clean,
                        )
                    }
                    Err(e) => (
                        false,
                        json!({ "error": self.security.redactor.redact(&e.message) }),
                    ),
                };
                let updated = self.hub.connections.update_health(
                    id,
                    if healthy {
                        ConnectionHealth::Healthy
                    } else {
                        ConnectionHealth::Unreachable
                    },
                )?;
                Ok(json!({ "connection": updated, "healthy": healthy, "details": details }))
            }
            methods::CONNECTION_REMOVE => {
                let id = req_str(&params, "id")?;
                Ok(json!({ "removed": self.hub.connections.remove(id)? }))
            }

            // --- Artifacts & Preview Bridge ---
            methods::ARTIFACT_LIST => {
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                Ok(json!({ "artifacts": self.hub.artifacts.list(limit)? }))
            }
            methods::ARTIFACT_GET => {
                let id = req_str(&params, "id")?;
                let art = self
                    .hub
                    .artifacts
                    .get(id)?
                    .ok_or_else(|| RpcError::not_found(format!("artifact `{id}` not found")))?;
                Ok(serde_json::to_value(art).unwrap())
            }
            methods::ARTIFACT_PREVIEW_URL => {
                let id = req_str(&params, "id")?;
                if self.hub.artifacts.get(id)?.is_none() {
                    return Err(RpcError::not_found(format!("artifact `{id}` not found")));
                }
                Ok(json!({ "previewUrl": self.hub.preview_bridge.artifact_url(id) }))
            }

            // --- Diagnostics, Remediations & Doctor ---
            methods::DIAGNOSTIC_LIST => {
                let scope = parse_scope_opt(&params);
                let include_resolved = params
                    .get("includeResolved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Ok(json!({
                    "diagnostics": self.telemetry.diagnostics.list(scope.as_ref(), include_resolved)
                }))
            }
            methods::DIAGNOSTIC_RESOLVE => {
                let id = req_str(&params, "id")?;
                Ok(json!({ "resolved": self.telemetry.diagnostics.resolve(id) }))
            }
            methods::REMEDIATION_LIST => {
                let items: Vec<Value> = self
                    .telemetry
                    .diagnostics
                    .list_remediations()
                    .into_iter()
                    .map(|(diag_id, plan)| json!({ "diagnosticId": diag_id, "plan": plan }))
                    .collect();
                Ok(json!({ "remediations": items }))
            }
            methods::REMEDIATION_APPLY => {
                let rem_id = req_str(&params, "remediationId")?;
                let approval_id = params.get("approvalId").and_then(|v| v.as_str());
                let (diag, plan) = self
                    .telemetry
                    .diagnostics
                    .find_remediation(rem_id)
                    .ok_or_else(|| {
                        RpcError::not_found(format!("remediation `{rem_id}` not found"))
                    })?;
                let outcome = self
                    .telemetry
                    .remediation
                    .apply(
                        caller,
                        diag.scope.clone(),
                        EnvTier::Local,
                        Some(diag.id.clone()),
                        &plan,
                        approval_id,
                        Some(self),
                    )
                    .await?;
                Ok(serde_json::to_value(outcome).unwrap())
            }
            methods::DOCTOR_RUN => {
                let default_tools = ["git", "docker", "python3", "node", "cargo", "sh"];
                let custom_tools: Vec<String> = params
                    .get("tools")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let tool_refs: Vec<&str> = if custom_tools.is_empty() {
                    default_tools.to_vec()
                } else {
                    custom_tools.iter().map(String::as_str).collect()
                };
                let toolchains = self.security.network.probe_toolchains(&tool_refs);
                let (os, arch) = host_os_arch();
                Ok(json!({
                    "os": os,
                    "arch": arch,
                    "vaultBackend": self.security.vault.backend_name(),
                    "networkPolicy": self.security.network.get_policy()?,
                    "toolchains": toolchains,
                    "services": self.dag.services.list(),
                    "openDiagnostics": self.telemetry.diagnostics.list(None, false).len(),
                }))
            }

            // --- Secrets, Approvals & Audit ---
            methods::SECRET_SET => {
                if !caller.can_decide_approvals() {
                    return Err(RpcError::unauthorized(
                        "mcp-agent is not allowed to write secrets to Vault",
                    ));
                }
                let key = req_str(&params, "key")?;
                let value = req_str(&params, "value")?;
                self.security
                    .vault
                    .set(key, Zeroizing::new(value.to_string()))?;
                let _ = self.security.audit.record(
                    caller.as_str(),
                    caller,
                    ExecutionScope::global(),
                    "secret.set",
                    key,
                    EnvTier::Local,
                    RiskLevel::Mutate,
                    "ok",
                    0,
                    None,
                    Some("secret stored in Vault"),
                );
                Ok(json!({ "key": key, "stored": true }))
            }
            methods::SECRET_LIST => Ok(json!({ "keys": self.security.vault.list_keys() })),
            methods::SECRET_DELETE => {
                if !caller.can_decide_approvals() {
                    return Err(RpcError::unauthorized(
                        "mcp-agent is not allowed to delete secrets from Vault",
                    ));
                }
                let key = req_str(&params, "key")?;
                let deleted = self.security.vault.delete(key)?;
                Ok(json!({ "key": key, "deleted": deleted }))
            }
            methods::APPROVAL_LIST => {
                let pending_only = params
                    .get("pendingOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                Ok(json!({
                    "approvals": self.security.gate.list_approvals(pending_only)?
                }))
            }
            methods::APPROVAL_DECIDE => {
                let approval_id = req_str(&params, "approvalId")?;
                let approve = params
                    .get("approve")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| RpcError::invalid_params("missing boolean `approve`"))?;
                let updated = self
                    .security
                    .gate
                    .decide_approval(caller, approval_id, approve)?;
                self.telemetry.event_bus.emit(
                    updated.scope.clone(),
                    KernelEvent::ApprovalDecided {
                        approval_id: updated.approval_id.clone(),
                        decision: updated.decision,
                    },
                );
                Ok(serde_json::to_value(updated).unwrap())
            }
            methods::AUDIT_LIST => {
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                Ok(json!({ "records": self.security.audit.list(limit)? }))
            }

            // --- Modules ---
            methods::MODULE_LIST => Ok(json!({ "modules": self.host.list_modules().await })),
            methods::MODULE_INSPECT => {
                let id = req_str(&params, "id")?;
                let info = self.host.inspect_module(id).await?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::MODULE_ENABLE => {
                let id = req_str(&params, "id")?;
                let info = self.host.set_enabled(id, true).await?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::MODULE_DISABLE => {
                let id = req_str(&params, "id")?;
                let info = self.host.set_enabled(id, false).await?;
                Ok(serde_json::to_value(info).unwrap())
            }
            methods::MODULE_DETECT => {
                let path = req_str(&params, "path")?;
                let matches = self.host.detect_workspace(Path::new(path));
                Ok(json!({ "detections": matches }))
            }
            methods::MODULE_RUN_TASK => {
                let module_id = req_str(&params, "moduleId")?;
                let task_id = req_str(&params, "taskId")?;
                let scope = parse_scope_opt(&params).unwrap_or_default();
                let env_tier: EnvTier = params
                    .get("envTier")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(EnvTier::Local);
                let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
                let approval_id = params.get("approvalId").and_then(|v| v.as_str());
                self.host
                    .run_task(
                        caller,
                        module_id,
                        task_id,
                        scope,
                        env_tier,
                        input,
                        approval_id,
                    )
                    .await
            }
            methods::MODULE_PREVIEW => {
                let scope = parse_scope_opt(&params).unwrap_or_default();
                let path = req_str(&params, "path")?;
                let mime = params.get("mime").and_then(|v| v.as_str());
                let ir = self.host.preview(scope, path, mime).await?;
                Ok(serde_json::to_value(ir).unwrap())
            }
            methods::MODULE_DIFF => {
                let scope = parse_scope_opt(&params).unwrap_or_default();
                let left = params.get("left").cloned().unwrap_or(Value::Null);
                let right = params.get("right").cloned().unwrap_or(Value::Null);
                let mime = params.get("mime").and_then(|v| v.as_str());
                let ext = params.get("ext").and_then(|v| v.as_str());
                let ir = self.host.diff(scope, left, right, mime, ext).await?;
                Ok(serde_json::to_value(ir).unwrap())
            }

            // --- Dynamic MCP Core & Module Routing ---
            methods::MCP_TOOLS_LIST => Ok(json!({
                "tools": self.host.list_dynamic_mcp_tools()
            })),
            methods::MCP_TOOLS_CALL => {
                let name = req_str(&params, "name")?;
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let scope = parse_scope_opt(&params)
                    .or_else(|| parse_scope_opt(&args))
                    .unwrap_or_default();
                let approval_id = params
                    .get("approvalId")
                    .or_else(|| args.get("approvalId"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let (val, max_bytes) = self
                    .host
                    .call_dynamic_mcp_tool(caller, name, scope, args, approval_id.as_deref())
                    .await?;
                let clean = self.security.redactor.redact_json(&val);
                let (text, truncated) = truncate_json_value_budget(&clean, max_bytes);
                Ok(json!({
                    "content": strip_ansi(&text),
                    "truncated": truncated,
                    "maxBytes": max_bytes,
                }))
            }
            methods::MCP_OVERVIEW => {
                let scope = parse_scope_opt(&params);
                let overview = self.build_overview(scope.as_ref()).await?;
                let clean = self.security.redactor.redact_json(&overview);
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_OVERVIEW);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }
            methods::MCP_DIAGNOSTICS => {
                let scope = parse_scope_opt(&params);
                let diags = self.telemetry.diagnostics.list(scope.as_ref(), false);
                let clean = self
                    .security
                    .redactor
                    .redact_json(&json!({ "diagnostics": diags }));
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_DIAGNOSTICS);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }
            methods::MCP_RUNTIME => {
                let action = params
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("status");
                let payload = match action {
                    "logs" => {
                        let source = params.get("source").and_then(|v| v.as_str());
                        let limit =
                            params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                        json!({
                            "logs": self.telemetry.log_ring.tail(None, source, limit, true)
                        })
                    }
                    _ => json!({
                        "services": self.dag.services.list(),
                        "checks": self.dag.checks.list_reports(),
                    }),
                };
                let clean = self.security.redactor.redact_json(&payload);
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_RUNTIME);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }
            methods::MCP_TERMINAL => {
                let sid = params.get("sessionId").and_then(|v| v.as_str());
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
                let payload = if let Some(session_id) = sid {
                    json!({
                        "sessionId": session_id,
                        "blocks": self.session.pty.recent_blocks(session_id, limit)?,
                    })
                } else {
                    json!({ "sessions": self.session.pty.list() })
                };
                let clean = self.security.redactor.redact_json(&payload);
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_TERMINAL);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }
            methods::MCP_INSPECT => {
                let mode = params
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("preview");
                let scope = parse_scope_opt(&params).unwrap_or_default();
                let payload = match mode {
                    "query" => {
                        let conn_id = req_str(&params, "connectionId")?;
                        let statement = req_str(&params, "statement")?;
                        let sess = self.session.query.open(
                            ClientKind::McpAgent,
                            conn_id,
                            QuerySessionMode::ReadOnly,
                        )?;
                        let exec_res = self
                            .session
                            .query
                            .execute(
                                ClientKind::McpAgent,
                                QueryExecReq {
                                    session_id: sess.session_id.clone(),
                                    statement: statement.to_string(),
                                    params: Vec::new(),
                                    opts: Default::default(),
                                    approval_id: None,
                                },
                                self.host.as_ref(),
                            )
                            .await;
                        self.session.query.close(&sess.session_id);
                        serde_json::to_value(exec_res?).unwrap()
                    }
                    "diff" => {
                        let left = params.get("left").cloned().unwrap_or(Value::Null);
                        let right = params.get("right").cloned().unwrap_or(Value::Null);
                        let mime = params.get("mime").and_then(|v| v.as_str());
                        let ext = params.get("ext").and_then(|v| v.as_str());
                        serde_json::to_value(self.host.diff(scope, left, right, mime, ext).await?)
                            .unwrap()
                    }
                    _ => {
                        let path = req_str(&params, "path")?;
                        let mime = params.get("mime").and_then(|v| v.as_str());
                        serde_json::to_value(self.host.preview(scope, path, mime).await?).unwrap()
                    }
                };
                let clean = self.security.redactor.redact_json(&payload);
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_INSPECT);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }
            methods::MCP_ACTION => {
                let kind = params
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("task");
                let scope = parse_scope_opt(&params).unwrap_or_default();
                let approval_id = params.get("approvalId").and_then(|v| v.as_str());
                let res = match kind {
                    "remediation" => {
                        let rem_id = req_str(&params, "remediationId")?;
                        let (diag, plan) = self
                            .telemetry
                            .diagnostics
                            .find_remediation(rem_id)
                            .ok_or_else(|| {
                                RpcError::not_found(format!("remediation `{rem_id}` not found"))
                            })?;
                        let outcome = self
                            .telemetry
                            .remediation
                            .apply(
                                caller,
                                diag.scope.clone(),
                                EnvTier::Local,
                                Some(diag.id.clone()),
                                &plan,
                                approval_id,
                                Some(self),
                            )
                            .await?;
                        serde_json::to_value(outcome).unwrap()
                    }
                    _ => {
                        let module_id = req_str(&params, "moduleId")?;
                        let task_id = req_str(&params, "taskId")?;
                        let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
                        self.host
                            .run_task(
                                caller,
                                module_id,
                                task_id,
                                scope,
                                EnvTier::Local,
                                input,
                                approval_id,
                            )
                            .await?
                    }
                };
                let clean = self.security.redactor.redact_json(&res);
                let (text, truncated) = truncate_json_value_budget(&clean, MCP_BUDGET_ACTION);
                Ok(json!({ "content": strip_ansi(&text), "truncated": truncated }))
            }

            _ => Err(RpcError::not_found(format!(
                "unknown RPC method `{method}`"
            ))),
        }
    }

    async fn build_overview(&self, scope: Option<&ExecutionScope>) -> Result<Value, RpcError> {
        let workspaces = self.hub.workspaces.list_workspaces()?;
        let services = self.dag.services.list();
        let connections = self.hub.connections.list()?;
        let open_diagnostics = self.telemetry.diagnostics.list(scope, false);
        let recent_checks = self.dag.checks.list_reports();
        let ptys = self.session.pty.list();
        let modules = self.host.list_modules().await;
        Ok(json!({
            "workspaces": workspaces,
            "services": services,
            "connections": connections,
            "openDiagnostics": open_diagnostics,
            "recentChecks": recent_checks,
            "activePtys": ptys,
            "modules": modules.into_iter().map(|m| json!({
                "id": m.manifest.id,
                "runtime": m.manifest.runtime,
                "enabled": m.enabled,
                "runningSidecar": m.running_sidecar,
            })).collect::<Vec<_>>(),
        }))
    }
}

impl IpcHandler for KovaKernel {
    fn handle_rpc<'a>(
        &'a self,
        client_kind: ClientKind,
        method: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
        Box::pin(async move { self.dispatch_rpc(client_kind, method, params).await })
    }

    fn subscribe_events(
        &self,
        from_seq: u64,
    ) -> (Vec<EventEnvelope>, bool, broadcast::Receiver<EventEnvelope>) {
        self.telemetry.event_bus.subscribe(from_seq)
    }
}

impl RemediationCallbacks for KovaKernel {
    fn start_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), RpcError>> + Send + 'a>> {
        Box::pin(async move {
            self.dag.services.up(Some(service_id)).await?;
            Ok(())
        })
    }

    fn restart_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), RpcError>> + Send + 'a>> {
        Box::pin(async move {
            let _ = self.dag.services.down(Some(service_id)).await;
            self.dag.services.up(Some(service_id)).await?;
            Ok(())
        })
    }

    fn probe_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, RpcError>> + Send + 'a>> {
        Box::pin(async move { self.dag.services.probe_service(service_id).await })
    }

    fn rerun_check<'a>(
        &'a self,
        check_id: &'a str,
        failed_only: bool,
    ) -> Pin<Box<dyn Future<Output = Result<bool, RpcError>> + Send + 'a>> {
        Box::pin(async move {
            let report = self.dag.checks.run(check_id, failed_only).await?;
            Ok(report.failed == 0)
        })
    }

    fn invoke_module_action<'a>(
        &'a self,
        caller: ClientKind,
        module_id: &'a str,
        action: &'a str,
        scope: ExecutionScope,
        input: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
        Box::pin(async move {
            self.host
                .run_task(
                    caller,
                    module_id,
                    action,
                    scope,
                    EnvTier::Local,
                    input,
                    None,
                )
                .await
        })
    }
}

fn req_str<'a>(params: &'a Value, field: &str) -> Result<&'a str, RpcError> {
    params
        .get(field)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params(format!("missing required string field `{field}`")))
}

fn parse_scope_opt(params: &Value) -> Option<ExecutionScope> {
    params
        .get("scope")
        .and_then(|v| serde_json::from_value::<ExecutionScope>(v.clone()).ok())
}
