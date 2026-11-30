use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kova_protocol::manifest::{
    SidecarCancelParams, SidecarHealthResult, SidecarInitParams, SidecarInitResult,
    SidecarInvokeParams,
};
use kova_protocol::rpc::{RpcError, RpcId, RpcRequest, RpcResponse, PROTOCOL_VERSION};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::security::RiskLevel;
use kova_protocol::telemetry::LogLevel;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::host::registry::LoadedModule;
use crate::platform::process::{spawn_managed_process, terminate_process_tree, ManagedProcess};
use crate::security::SecurityEngine;
use crate::storage::KernelStorage;
use crate::telemetry::TelemetryEngine;

const DEFAULT_IDLE_TTL_SECS: u64 = 300;
const DEFAULT_SIDECAR_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_MAX_RESTARTS: u32 = 5;

type PendingCalls = Arc<Mutex<HashMap<RpcId, oneshot::Sender<RpcResponse>>>>;

struct SidecarHandle {
    module_id: String,
    pid: u32,
    pgid_or_job: i64,
    idle_ttl: Duration,
    last_used: Mutex<Instant>,
    out_tx: mpsc::Sender<String>,
    pending: PendingCalls,
    next_id: AtomicU64,
    alive: Arc<std::sync::atomic::AtomicBool>,
    reader_task: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
    writer_task: tokio::task::JoinHandle<()>,
    child: Arc<Mutex<ManagedProcess>>,
}

impl SidecarHandle {
    async fn send_rpc(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<(RpcId, Value), RpcError> {
        *self.last_used.lock().await = Instant::now();
        let id = RpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = RpcRequest::new(id.clone(), method, params);
        let line = serde_json::to_string(&req)
            .map_err(|e| RpcError::internal(format!("sidecar request encode failed: {e}")))?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);

        if self.out_tx.send(line).await.is_err() {
            self.pending.lock().await.remove(&id);
            self.alive.store(false, Ordering::SeqCst);
            return Err(RpcError::internal(format!(
                "sidecar `{}` stdin pipe closed",
                self.module_id
            )));
        }

        let resp = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => {
                self.alive.store(false, Ordering::SeqCst);
                return Err(RpcError::internal(format!(
                    "sidecar `{}` crashed or disconnected mid-request",
                    self.module_id
                )));
            }
            Err(_) => {
                self.pending.lock().await.remove(&id);
                let _ = self.send_cancel_best_effort(id.clone()).await;
                return Err(RpcError::timeout(format!(
                    "sidecar `{}` method `{method}` timed out after {}ms",
                    self.module_id,
                    timeout.as_millis()
                )));
            }
        };

        *self.last_used.lock().await = Instant::now();
        if let Some(err) = resp.error {
            return Err(err);
        }
        Ok((id, resp.result.unwrap_or(Value::Null)))
    }

    async fn send_cancel_best_effort(&self, request_id: RpcId) {
        let cancel_id = RpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = RpcRequest::new(
            cancel_id,
            "stream.cancel",
            serde_json::to_value(SidecarCancelParams { request_id }).unwrap_or(Value::Null),
        );
        if let Ok(line) = serde_json::to_string(&req) {
            let _ = self.out_tx.send(line).await;
        }
    }

    async fn stop(&self, storage: &KernelStorage) {
        // Best-effort graceful JSON-RPC `shutdown`.
        let _ = self
            .send_rpc("shutdown", json!({}), Duration::from_millis(800))
            .await;

        self.alive.store(false, Ordering::SeqCst);
        terminate_process_tree(self.pid, self.pgid_or_job, Duration::from_secs(2)).await;
        {
            let mut proc = self.child.lock().await;
            let _ = tokio::time::timeout(Duration::from_secs(1), proc.child.wait()).await;
        }
        self.reader_task.abort();
        self.stderr_task.abort();
        self.writer_task.abort();
        let _ = storage.remove_process_lease(self.pid);
    }
}

/// Manages multi-language L3 stdio Sidecar processes (lazy spawn, reuse, idle TTL reap, crash recovery).
pub struct L3SidecarManager {
    running: Arc<Mutex<HashMap<String, Arc<SidecarHandle>>>>,
    restarts: Arc<Mutex<HashMap<String, u32>>>,
    storage: Arc<KernelStorage>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
    reaper_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl L3SidecarManager {
    pub fn new(
        storage: Arc<KernelStorage>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
    ) -> Self {
        let running = Arc::new(Mutex::new(HashMap::new()));
        let restarts = Arc::new(Mutex::new(HashMap::new()));
        let mgr = Self {
            running,
            restarts,
            storage,
            security,
            telemetry,
            reaper_task: std::sync::Mutex::new(None),
        };
        mgr.start_idle_reaper();
        mgr
    }

    fn start_idle_reaper(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let running = Arc::clone(&self.running);
        let storage = Arc::clone(&self.storage);
        let task = handle.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let snapshot: Vec<(String, Arc<SidecarHandle>)> = {
                    let guard = running.lock().await;
                    guard
                        .iter()
                        .map(|(k, v)| (k.clone(), Arc::clone(v)))
                        .collect()
                };
                for (mod_id, sidecar) in snapshot {
                    let idle_elapsed = sidecar.last_used.lock().await.elapsed();
                    let dead = !sidecar.alive.load(Ordering::SeqCst);
                    if dead || idle_elapsed >= sidecar.idle_ttl {
                        let removed = running.lock().await.remove(&mod_id);
                        if let Some(sc) = removed {
                            sc.stop(&storage).await;
                        }
                    }
                }
            }
        });
        *self.reaper_task.lock().unwrap() = Some(task);
    }

    pub async fn is_running(&self, module_id: &str) -> bool {
        let guard = self.running.lock().await;
        guard
            .get(module_id)
            .is_some_and(|s| s.alive.load(Ordering::SeqCst))
    }

    /// Invokes a method on an L3 sidecar, spawning lazily and automatically recovering once from crashes.
    pub async fn invoke(
        &self,
        module: &LoadedModule,
        method: &str,
        scope: ExecutionScope,
        params: Value,
        env_tier: EnvTier,
        risk: RiskLevel,
    ) -> Result<Value, RpcError> {
        let timeout = Duration::from_millis(
            module
                .manifest
                .runtime_config
                .timeout_ms
                .unwrap_or(DEFAULT_SIDECAR_TIMEOUT_MS),
        );
        let invoke_params = serde_json::to_value(SidecarInvokeParams {
            method: method.to_string(),
            scope,
            params,
            env_tier,
            risk,
        })
        .map_err(|e| RpcError::internal(e.to_string()))?;

        let handle = self.ensure_started(module).await?;
        let res = match handle
            .send_rpc("invoke", invoke_params.clone(), timeout)
            .await
        {
            Ok((_, val)) => Ok(self.security.redactor.redact_json(&val)),
            Err(err) if !handle.alive.load(Ordering::SeqCst) => {
                // Sidecar crashed mid-flight: reap dead handle and record crash restart.
                self.evict_dead(&module.manifest.id).await;
                let max_restarts = module
                    .manifest
                    .runtime_config
                    .max_restarts
                    .unwrap_or(DEFAULT_MAX_RESTARTS);
                let count = {
                    let mut r = self.restarts.lock().await;
                    let c = r.entry(module.manifest.id.clone()).or_insert(0);
                    *c += 1;
                    *c
                };
                if count <= max_restarts {
                    // Respawn cleanly for crash-recovery resilience.
                    let recovered = self.ensure_started(module).await?;
                    let (_, val) = recovered.send_rpc("invoke", invoke_params, timeout).await?;
                    Ok(self.security.redactor.redact_json(&val))
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        };
        res.map_err(|err| self.redact_rpc_error(err))
    }

    fn redact_rpc_error(&self, mut err: RpcError) -> RpcError {
        err.message = self.security.redactor.redact(&err.message);
        if let Some(data) = err.data {
            err.data = Some(self.security.redactor.redact_json(&data));
        }
        err
    }

    pub async fn health(&self, module: &LoadedModule) -> Result<SidecarHealthResult, RpcError> {
        let handle = self.ensure_started(module).await?;
        let (_, val) = handle
            .send_rpc("health", json!({}), Duration::from_secs(5))
            .await?;
        serde_json::from_value(val).map_err(|e| {
            RpcError::internal(format!(
                "sidecar `{}` returned invalid health payload: {e}",
                module.manifest.id
            ))
        })
    }

    pub async fn stop_module(&self, module_id: &str) {
        let removed = self.running.lock().await.remove(module_id);
        if let Some(sc) = removed {
            sc.stop(&self.storage).await;
        }
    }

    pub async fn shutdown_all(&self) {
        if let Some(reaper) = self.reaper_task.lock().unwrap().take() {
            reaper.abort();
        }
        let all: Vec<Arc<SidecarHandle>> = {
            let mut guard = self.running.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for sc in all {
            sc.stop(&self.storage).await;
        }
    }

    async fn evict_dead(&self, module_id: &str) {
        let removed = self.running.lock().await.remove(module_id);
        if let Some(sc) = removed {
            sc.stop(&self.storage).await;
        }
    }

    async fn ensure_started(&self, module: &LoadedModule) -> Result<Arc<SidecarHandle>, RpcError> {
        {
            let guard = self.running.lock().await;
            if let Some(existing) = guard.get(&module.manifest.id) {
                if existing.alive.load(Ordering::SeqCst) {
                    return Ok(Arc::clone(existing));
                }
            }
        }
        self.evict_dead(&module.manifest.id).await;

        let entry = module
            .manifest
            .runtime_config
            .entry
            .as_deref()
            .ok_or_else(|| {
                RpcError::invalid_params(format!(
                    "L3 module `{}` missing runtimeConfig.entry",
                    module.manifest.id
                ))
            })?;

        let exe_path = resolve_sidecar_executable(&module.root_dir, entry);

        let resolved_args: Vec<String> = module
            .manifest
            .runtime_config
            .args
            .iter()
            .map(|a| {
                let maybe_rel = module.root_dir.join(a);
                if maybe_rel.is_file() {
                    maybe_rel.to_string_lossy().into_owned()
                } else {
                    a.clone()
                }
            })
            .collect();

        let env = BTreeMap::new();
        let mut managed = spawn_managed_process(
            &exe_path,
            &resolved_args,
            Some(&module.root_dir),
            &env,
            true,
            true,
            true,
        )?;

        let pid = managed.pid;
        let pgid_or_job = managed.pgid_or_job;
        let _ = self
            .storage
            .insert_process_lease(&managed.to_lease("sidecar", &module.manifest.id));

        let mut stdin = managed
            .child
            .stdin
            .take()
            .ok_or_else(|| RpcError::internal("sidecar stdin unavailable"))?;
        let stdout = managed
            .child
            .stdout
            .take()
            .ok_or_else(|| RpcError::internal("sidecar stdout unavailable"))?;
        let stderr = managed
            .child
            .stderr
            .take()
            .ok_or_else(|| RpcError::internal("sidecar stderr unavailable"))?;

        let (out_tx, mut out_rx) = mpsc::channel::<String>(128);
        let pending: PendingCalls = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let writer_alive = Arc::clone(&alive);
        let writer_task = tokio::spawn(async move {
            while let Some(line) = out_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    writer_alive.store(false, Ordering::SeqCst);
                    break;
                }
            }
        });

        let pending_reader = Arc::clone(&pending);
        let reader_alive = Arc::clone(&alive);
        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(resp) = serde_json::from_str::<RpcResponse>(trimmed) {
                    if let Some(tx) = pending_reader.lock().await.remove(&resp.id) {
                        let _ = tx.send(resp);
                    }
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
            pending_reader.lock().await.clear();
        });

        let telemetry_err = Arc::clone(&self.telemetry);
        let err_source = format!("sidecar:{}", module.manifest.id);
        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                telemetry_err.log_ring.append(
                    ExecutionScope::global(),
                    &err_source,
                    LogLevel::Warn,
                    &line,
                );
            }
        });

        let idle_ttl = Duration::from_secs(
            module
                .manifest
                .runtime_config
                .idle_ttl_secs
                .unwrap_or(DEFAULT_IDLE_TTL_SECS)
                .max(1),
        );

        let handle = Arc::new(SidecarHandle {
            module_id: module.manifest.id.clone(),
            pid,
            pgid_or_job,
            idle_ttl,
            last_used: Mutex::new(Instant::now()),
            out_tx,
            pending,
            next_id: AtomicU64::new(1),
            alive,
            reader_task,
            stderr_task,
            writer_task,
            child: Arc::new(Mutex::new(managed)),
        });

        // Perform mandatory JSON-RPC 2.0 `initialize` handshake.
        let init_params = serde_json::to_value(SidecarInitParams {
            module_id: module.manifest.id.clone(),
            protocol_version: PROTOCOL_VERSION.to_string(),
            module_dir: module.root_dir.to_string_lossy().into_owned(),
            capabilities: module.granted_capabilities.iter().copied().collect(),
        })
        .map_err(|e| RpcError::internal(e.to_string()))?;

        let (_, init_val) = match handle
            .send_rpc("initialize", init_params, Duration::from_secs(10))
            .await
        {
            Ok(res) => res,
            Err(err) => {
                handle.stop(&self.storage).await;
                return Err(err);
            }
        };

        let _init_res: SidecarInitResult = serde_json::from_value(init_val).map_err(|e| {
            RpcError::internal(format!(
                "sidecar `{}` returned invalid initialize result: {e}",
                module.manifest.id
            ))
        })?;

        self.running
            .lock()
            .await
            .insert(module.manifest.id.clone(), Arc::clone(&handle));
        Ok(handle)
    }
}

/// Helper resolving module root directory path safely.
pub fn default_modules_dir(kova_home: &std::path::Path) -> PathBuf {
    kova_home.join("modules")
}

/// Resolves an L3 sidecar binary across module directory, optional `KOVA_SIDECAR_DIR`,
/// sibling executable directories (e.g. `target/debug` alongside `kovad` / test binaries),
/// and finally `PATH` lookup.
fn resolve_sidecar_executable(module_root: &std::path::Path, entry: &str) -> String {
    let names: Vec<String> = if cfg!(windows) && !entry.ends_with(".exe") {
        vec![format!("{entry}.exe"), entry.to_string()]
    } else {
        vec![entry.to_string()]
    };

    let mut search_dirs: Vec<PathBuf> = vec![module_root.to_path_buf()];
    if let Some(dir) = std::env::var_os("KOVA_SIDECAR_DIR") {
        let p = PathBuf::from(dir);
        if p.is_dir() {
            search_dirs.push(p);
        }
    }
    if let Ok(curr_exe) = std::env::current_exe() {
        if let Some(parent) = curr_exe.parent() {
            search_dirs.push(parent.to_path_buf());
            // Integration test binaries live in `target/<profile>/deps/`, while workspace bins live in `target/<profile>/`.
            if parent.file_name().and_then(|s| s.to_str()) == Some("deps") {
                if let Some(grandparent) = parent.parent() {
                    search_dirs.push(grandparent.to_path_buf());
                }
            }
        }
    }

    for dir in search_dirs {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }

    entry.to_string()
}
