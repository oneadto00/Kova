use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kova_protocol::dag::ServiceSpec;
use kova_protocol::manifest::ModuleRuntimeTier;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::security::{Capability, RiskLevel};
use kova_protocol::telemetry::{DiagnosticSeverity, LogLevel, RemediationPlan};
use rquickjs::{Context, Function, Object, Runtime};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::dag::service::ServiceManager;
use crate::host::l3_sidecar::L3SidecarManager;
use crate::host::registry::{LoadedModule, ModuleRegistry};
use crate::hub::workspace::resolve_sandboxed_path;
use crate::hub::HubEngine;
use crate::platform::port::check_port_owner;
use crate::security::SecurityEngine;
use crate::telemetry::TelemetryEngine;

const DEFAULT_MAX_MEMORY_MB: u32 = 32;
const DEFAULT_MAX_STACK_BYTES: usize = 512 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 15_000;

/// Domain-agnostic kernel capabilities exposed to L2 QuickJS modules under manifest capability checks.
#[derive(Clone)]
pub struct L2HostContext {
    pub kova_home: PathBuf,
    pub hub: Arc<HubEngine>,
    pub services: Arc<ServiceManager>,
    pub registry: Arc<ModuleRegistry>,
    pub sidecars: Arc<L3SidecarManager>,
    pub security: Arc<SecurityEngine>,
    pub telemetry: Arc<TelemetryEngine>,
}

/// Executes an L2 isolated QuickJS module handler with strict memory/stack/timeout ceilings
/// and capability-gated `KovaHost` API bindings.
pub async fn invoke_l2_handler(
    module: LoadedModule,
    handler_name: String,
    scope: ExecutionScope,
    workspace_root: Option<PathBuf>,
    params: Value,
    host_ctx: L2HostContext,
) -> Result<Value, RpcError> {
    let entry_rel = module
        .manifest
        .runtime_config
        .entry
        .clone()
        .ok_or_else(|| {
            RpcError::invalid_params(format!(
                "L2 module `{}` missing runtimeConfig.entry",
                module.manifest.id
            ))
        })?;
    let script_path = module.root_dir.join(&entry_rel);
    let script_src = tokio::fs::read_to_string(&script_path).await.map_err(|e| {
        RpcError::internal(format!(
            "failed reading L2 script `{}`: {e}",
            script_path.display()
        ))
    })?;

    let max_mem_mb = module
        .manifest
        .runtime_config
        .max_memory_mb
        .unwrap_or(DEFAULT_MAX_MEMORY_MB)
        .max(2);
    let timeout_ms = module
        .manifest
        .runtime_config
        .timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .max(50);

    let rt_handle = tokio::runtime::Handle::current();

    tokio::task::spawn_blocking(move || {
        run_quickjs_sandbox(
            &module,
            &script_src,
            &handler_name,
            &scope,
            workspace_root,
            &params,
            max_mem_mb,
            timeout_ms,
            &host_ctx,
            rt_handle,
        )
    })
    .await
    .map_err(|e| RpcError::internal(format!("L2 QuickJS worker failed: {e}")))?
}

#[allow(clippy::too_many_arguments)]
fn run_quickjs_sandbox(
    module: &LoadedModule,
    script_src: &str,
    handler_name: &str,
    scope: &ExecutionScope,
    workspace_root: Option<PathBuf>,
    params: &Value,
    max_mem_mb: u32,
    timeout_ms: u64,
    host_ctx: &L2HostContext,
    rt_handle: tokio::runtime::Handle,
) -> Result<Value, RpcError> {
    let rt = Runtime::new()
        .map_err(|e| RpcError::internal(format!("QuickJS runtime init failed: {e}")))?;
    rt.set_memory_limit((max_mem_mb as usize) * 1024 * 1024);
    rt.set_max_stack_size(DEFAULT_MAX_STACK_BYTES);

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let timed_out_flag = Arc::clone(&timed_out);
    rt.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() > deadline {
            timed_out_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    })));

    let ctx = Context::full(&rt)
        .map_err(|e| RpcError::internal(format!("QuickJS context init failed: {e}")))?;

    let result: Result<String, RpcError> = ctx.with(|js_ctx| {
        let globals = js_ctx.globals();
        let host_obj = Object::new(js_ctx.clone())
            .map_err(|e| RpcError::internal(format!("QuickJS host object init failed: {e}")))?;

        let sandbox_root = workspace_root
            .clone()
            .unwrap_or_else(|| module.root_dir.clone());

        // KovaHost.workspaceInfo() -> returns scope + resolved rootPath.
        let scope_info = scope.clone();
        let root_info = sandbox_root.clone();
        host_obj
            .set(
                "workspaceInfo",
                Function::new(js_ctx.clone(), move || -> String {
                    json!({
                        "scope": scope_info,
                        "rootPath": root_info.to_string_lossy(),
                    })
                    .to_string()
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.readFile(relPath) -> requires Capability::FsRead, strictly sandboxed.
        let can_fs_read = module.granted_capabilities.contains(&Capability::FsRead);
        let root_read = sandbox_root.clone();
        host_obj
            .set(
                "readFile",
                Function::new(js_ctx.clone(), move |rel_path: String| -> String {
                    if !can_fs_read {
                        return json!({"error": "missing capability FsRead"}).to_string();
                    }
                    match resolve_sandboxed_path(&root_read, &rel_path) {
                        Ok(target) => match std::fs::read_to_string(&target) {
                            Ok(content) => json!({"ok": true, "content": content}).to_string(),
                            Err(e) => json!({"error": e.to_string()}).to_string(),
                        },
                        Err(e) => json!({"error": e.message}).to_string(),
                    }
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.listDir(relPath) -> requires Capability::FsRead, strictly sandboxed.
        let root_list = sandbox_root.clone();
        host_obj
            .set(
                "listDir",
                Function::new(js_ctx.clone(), move |rel_path: String| -> String {
                    if !can_fs_read {
                        return json!({"error": "missing capability FsRead"}).to_string();
                    }
                    let rel = if rel_path.is_empty() { "." } else { &rel_path };
                    match resolve_sandboxed_path(&root_list, rel) {
                        Ok(target) => match std::fs::read_dir(&target) {
                            Ok(entries) => {
                                let mut names = Vec::new();
                                let mut files = Vec::new();
                                let mut dirs = Vec::new();
                                for e in entries.flatten() {
                                    let name = e.file_name().to_string_lossy().into_owned();
                                    let p = e.path();
                                    if p.is_dir() {
                                        dirs.push(name.clone());
                                    } else {
                                        files.push(name.clone());
                                    }
                                    names.push(name);
                                }
                                names.sort();
                                files.sort();
                                dirs.sort();
                                json!({
                                    "ok": true,
                                    "entries": names,
                                    "files": files,
                                    "dirs": dirs
                                })
                                .to_string()
                            }
                            Err(e) => json!({"error": e.to_string()}).to_string(),
                        },
                        Err(e) => json!({"error": e.message}).to_string(),
                    }
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.log(level, message) -> writes to LogRing (auto-redacted).
        let tel_log = Arc::clone(&host_ctx.telemetry);
        let scope_log = scope.clone();
        let mod_source = format!("module:{}", module.manifest.id);
        host_obj
            .set(
                "log",
                Function::new(js_ctx.clone(), move |level: String, message: String| {
                    let lvl = match level.to_ascii_lowercase().as_str() {
                        "error" => LogLevel::Error,
                        "warn" => LogLevel::Warn,
                        "debug" => LogLevel::Debug,
                        "trace" => LogLevel::Trace,
                        _ => LogLevel::Info,
                    };
                    tel_log
                        .log_ring
                        .append(scope_log.clone(), &mod_source, lvl, &message);
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.exec(exe, argsJson) -> requires ExecRegistered/ExecArbitrary, vectorized only.
        let can_exec = module
            .granted_capabilities
            .contains(&Capability::ExecRegistered)
            || module
                .granted_capabilities
                .contains(&Capability::ExecArbitrary);
        let root_exec = sandbox_root.clone();
        let sec_exec = Arc::clone(&host_ctx.security);
        host_obj
            .set(
                "exec",
                Function::new(js_ctx.clone(), move |exe: String, args_json: String| -> String {
                    if !can_exec {
                        return json!({"error": "missing capability ExecRegistered"}).to_string();
                    }
                    let args: Vec<String> = serde_json::from_str(&args_json).unwrap_or_default();
                    match Command::new(&exe).args(&args).current_dir(&root_exec).output() {
                        Ok(out) => json!({
                            "ok": out.status.success(),
                            "exitCode": out.status.code(),
                            "stdout": sec_exec.redactor.redact(&String::from_utf8_lossy(&out.stdout)),
                            "stderr": sec_exec.redactor.redact(&String::from_utf8_lossy(&out.stderr)),
                        })
                        .to_string(),
                        Err(e) => json!({"error": e.to_string()}).to_string(),
                    }
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.execToTempFile(exe, argsJson, extHint) -> writes raw stdout bytes to isolated staging file.
        let root_exec_tmp = sandbox_root.clone();
        let sec_exec_tmp = Arc::clone(&host_ctx.security);
        let staging_dir = host_ctx.kova_home.join("staging");
        host_obj
            .set(
                "execToTempFile",
                Function::new(
                    js_ctx.clone(),
                    move |exe: String, args_json: String, ext_hint: String| -> String {
                        if !can_exec {
                            return json!({"error": "missing capability ExecRegistered"}).to_string();
                        }
                        if let Err(e) = std::fs::create_dir_all(&staging_dir) {
                            return json!({"error": format!("staging dir init failed: {e}")}).to_string();
                        }
                        let args: Vec<String> = serde_json::from_str(&args_json).unwrap_or_default();
                        match Command::new(&exe).args(&args).current_dir(&root_exec_tmp).output() {
                            Ok(out) => {
                                let clean_ext: String = ext_hint
                                    .trim_start_matches('.')
                                    .chars()
                                    .filter(|c| c.is_ascii_alphanumeric())
                                    .take(16)
                                    .collect();
                                let file_name = if clean_ext.is_empty() {
                                    format!("stage-{}", Uuid::new_v4().simple())
                                } else {
                                    format!("stage-{}.{}", Uuid::new_v4().simple(), clean_ext)
                                };
                                let dest = staging_dir.join(file_name);
                                if let Err(e) = std::fs::write(&dest, &out.stdout) {
                                    return json!({"error": format!("staging write failed: {e}")})
                                        .to_string();
                                }
                                json!({
                                    "ok": out.status.success(),
                                    "exitCode": out.status.code(),
                                    "path": dest.to_string_lossy(),
                                    "sizeBytes": out.stdout.len(),
                                    "stderr": sec_exec_tmp.redactor.redact(&String::from_utf8_lossy(&out.stderr)),
                                })
                                .to_string()
                            }
                            Err(e) => json!({"error": e.to_string()}).to_string(),
                        }
                    },
                )
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.invokeDiffer(leftJson, rightJson, mime, ext) -> zero-coupling delegation to kernel differs.
        let diff_ctx = host_ctx.clone();
        let diff_scope = scope.clone();
        let diff_ws = workspace_root.clone();
        let diff_self_id = module.manifest.id.clone();
        let diff_rt = rt_handle.clone();
        host_obj
            .set(
                "invokeDiffer",
                Function::new(
                    js_ctx.clone(),
                    move |left_json: String, right_json: String, mime: String, ext: String| -> String {
                        let left: Value = serde_json::from_str(&left_json).unwrap_or(Value::Null);
                        let right: Value = serde_json::from_str(&right_json).unwrap_or(Value::Null);
                        let mime_opt = if mime.is_empty() { None } else { Some(mime.as_str()) };
                        let ext_opt = if ext.is_empty() { None } else { Some(ext.as_str()) };

                        let Some((target_mod, differ)) = diff_ctx.registry.find_differ_excluding(
                            mime_opt,
                            ext_opt,
                            Some(&diff_self_id),
                        ) else {
                            return json!({"error": format!("no external differ found for ext={ext:?} mime={mime:?}")}).to_string();
                        };

                        let mut params = json!({
                            "left": left,
                            "right": right,
                            "mime": mime_opt,
                            "ext": ext_opt,
                        });
                        if let Some(obj) = params.as_object_mut() {
                            obj.insert(
                                "_host".to_string(),
                                json!({
                                    "workspaceRoot": diff_ws.as_ref().map(|p| p.to_string_lossy().into_owned()),
                                    "kovaHome": diff_ctx.kova_home.to_string_lossy(),
                                    "previewCacheDir": diff_ctx.kova_home.join("preview_cache").to_string_lossy(),
                                }),
                            );
                        }

                        let res = match target_mod.manifest.runtime {
                            ModuleRuntimeTier::L3Sidecar => diff_rt.block_on(diff_ctx.sidecars.invoke(
                                &target_mod,
                                &differ.handler,
                                diff_scope.clone(),
                                params,
                                EnvTier::Local,
                                RiskLevel::Read,
                            )),
                            ModuleRuntimeTier::L2QuickJs => diff_rt.block_on(invoke_l2_handler(
                                target_mod,
                                differ.handler,
                                diff_scope.clone(),
                                diff_ws.clone(),
                                params,
                                diff_ctx.clone(),
                            )),
                            ModuleRuntimeTier::L1Declarative => Err(RpcError::invalid_params(
                                "L1 modules cannot host differs",
                            )),
                        };

                        match res {
                            Ok(ir) => json!({"ok": true, "result": ir}).to_string(),
                            Err(e) => json!({"error": e.message}).to_string(),
                        }
                    },
                )
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.checkPort(port) -> requires Capability::NetLocal, inspects local TCP listener owner.
        let can_net_local = module.granted_capabilities.contains(&Capability::NetLocal);
        host_obj
            .set(
                "checkPort",
                Function::new(js_ctx.clone(), move |port: u32| -> String {
                    if !can_net_local {
                        return json!({"error": "missing capability NetLocal"}).to_string();
                    }
                    if port == 0 || port > u16::MAX as u32 {
                        return json!({"error": "invalid TCP port"}).to_string();
                    }
                    let owner = check_port_owner(port as u16);
                    json!({
                        "ok": true,
                        "occupied": owner.is_some(),
                        "owner": owner,
                    })
                    .to_string()
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.probeTool(toolName) -> OS-aware host toolchain probe with R1 install guidance.
        let sec_probe = Arc::clone(&host_ctx.security);
        host_obj
            .set(
                "probeTool",
                Function::new(js_ctx.clone(), move |tool: String| -> String {
                    let res = sec_probe.network.probe_toolchains(&[tool.as_str()]);
                    json!({
                        "ok": true,
                        "status": res.into_iter().next(),
                    })
                    .to_string()
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.registerService(specJson) -> requires Capability::ServiceRegister, registers in P1 DAG.
        let can_reg_svc = module
            .granted_capabilities
            .contains(&Capability::ServiceRegister);
        let svc_mgr = Arc::clone(&host_ctx.services);
        let svc_scope = scope.clone();
        let svc_cwd = sandbox_root.clone();
        host_obj
            .set(
                "registerService",
                Function::new(js_ctx.clone(), move |spec_json: String| -> String {
                    if !can_reg_svc {
                        return json!({"error": "missing capability ServiceRegister"}).to_string();
                    }
                    let mut spec: ServiceSpec = match serde_json::from_str(&spec_json) {
                        Ok(s) => s,
                        Err(e) => {
                            return json!({"error": format!("invalid ServiceSpec: {e}")}).to_string()
                        }
                    };
                    if matches!(spec.scope, ExecutionScope::Global { cwd: None }) {
                        spec.scope = svc_scope.clone();
                    }
                    if spec.cwd.is_none() {
                        spec.cwd = Some(svc_cwd.to_string_lossy().into_owned());
                    }
                    match svc_mgr.register(spec) {
                        Ok(status) => json!({"ok": true, "status": status}).to_string(),
                        Err(e) => json!({"error": e.message}).to_string(),
                    }
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.emitDiagnostic(summary, snippet)
        let tel_diag = Arc::clone(&host_ctx.telemetry);
        let scope_diag = scope.clone();
        let diag_source = format!("module:{}", module.manifest.id);
        host_obj
            .set(
                "emitDiagnostic",
                Function::new(js_ctx.clone(), move |summary: String, snippet: String| {
                    tel_diag.diagnostics.ingest_structured(
                        scope_diag.clone(),
                        DiagnosticSeverity::Error,
                        &diag_source,
                        &summary,
                        &snippet,
                        None,
                        None,
                        None,
                        Vec::new(),
                    );
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.emitDiagnosticEx(diagJson) -> full structured diagnostic with file:line:col & R1/R2/R3 plans.
        let tel_diag_ex = Arc::clone(&host_ctx.telemetry);
        let scope_diag_ex = scope.clone();
        let diag_source_ex = format!("module:{}", module.manifest.id);
        host_obj
            .set(
                "emitDiagnosticEx",
                Function::new(js_ctx.clone(), move |diag_json: String| -> String {
                    let v: Value = match serde_json::from_str(&diag_json) {
                        Ok(val) => val,
                        Err(e) => return json!({"error": e.to_string()}).to_string(),
                    };
                    let severity: DiagnosticSeverity = v
                        .get("severity")
                        .and_then(|s| serde_json::from_value(s.clone()).ok())
                        .unwrap_or(DiagnosticSeverity::Error);
                    let source = v
                        .get("source")
                        .and_then(|s| s.as_str())
                        .unwrap_or(&diag_source_ex);
                    let summary = v
                        .get("summary")
                        .and_then(|s| s.as_str())
                        .unwrap_or("diagnostic");
                    let snippet = v.get("snippet").and_then(|s| s.as_str()).unwrap_or("");
                    let file_path = v.get("filePath").and_then(|s| s.as_str()).map(str::to_string);
                    let line = v.get("line").and_then(|n| n.as_u64()).map(|n| n as u32);
                    let col = v.get("col").and_then(|n| n.as_u64()).map(|n| n as u32);
                    let remediations: Vec<RemediationPlan> = v
                        .get("remediations")
                        .and_then(|r| serde_json::from_value(r.clone()).ok())
                        .unwrap_or_default();

                    let item = tel_diag_ex.diagnostics.ingest_structured(
                        scope_diag_ex.clone(),
                        severity,
                        source,
                        summary,
                        snippet,
                        file_path,
                        line,
                        col,
                        remediations,
                    );
                    json!({"ok": true, "diagnostic": item}).to_string()
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // KovaHost.worktreeHub(action, payloadJson) -> generic P3 WorkspaceHub worktree sync.
        let wt_hub = Arc::clone(&host_ctx.hub);
        let wt_scope = scope.clone();
        host_obj
            .set(
                "worktreeHub",
                Function::new(js_ctx.clone(), move |action: String, payload_json: String| -> String {
                    let payload: Value = serde_json::from_str(&payload_json).unwrap_or_else(|_| json!({}));
                    let default_project_id = match &wt_scope {
                        ExecutionScope::Project { project_id }
                        | ExecutionScope::Worktree { project_id, .. } => Some(project_id.clone()),
                        ExecutionScope::Global { .. } => None,
                    };
                    match action.as_str() {
                        "list" => {
                            let pid = payload
                                .get("projectId")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                                .or(default_project_id);
                            match wt_hub.workspaces.list_worktrees(pid.as_deref()) {
                                Ok(wts) => json!({"ok": true, "worktrees": wts}).to_string(),
                                Err(e) => json!({"error": e.message}).to_string(),
                            }
                        }
                        "add" => {
                            let Some(pid) = payload
                                .get("projectId")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                                .or(default_project_id)
                            else {
                                return json!({"ok": false, "skipped": "no active projectId"}).to_string();
                            };
                            let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("worktree");
                            let branch = payload.get("branch").and_then(|v| v.as_str()).unwrap_or("HEAD");
                            let path = payload.get("path").and_then(|v| v.as_str()).unwrap_or("");
                            match wt_hub.workspaces.add_worktree(&pid, name, branch, Path::new(path)) {
                                Ok(wt) => json!({"ok": true, "worktree": wt}).to_string(),
                                Err(e) => json!({"error": e.message}).to_string(),
                            }
                        }
                        "remove" => {
                            if let Some(id) = payload.get("id").and_then(|v| v.as_str()) {
                                match wt_hub.workspaces.remove_worktree(id) {
                                    Ok(removed) => json!({"ok": true, "removed": removed}).to_string(),
                                    Err(e) => json!({"error": e.message}).to_string(),
                                }
                            } else if let Some(path) = payload.get("path").and_then(|v| v.as_str()) {
                                let p = Path::new(path);
                                let target_canon = std::fs::canonicalize(p)
                                    .or_else(|_| {
                                        let parent = p.parent().unwrap_or_else(|| Path::new("."));
                                        let name = p.file_name().ok_or_else(|| {
                                            std::io::Error::new(std::io::ErrorKind::NotFound, "")
                                        })?;
                                        Ok::<PathBuf, std::io::Error>(
                                            std::fs::canonicalize(parent)?.join(name),
                                        )
                                    })
                                    .unwrap_or_else(|_| p.to_path_buf())
                                    .to_string_lossy()
                                    .into_owned();
                                let mut removed = false;
                                if let Ok(all) = wt_hub.workspaces.list_worktrees(None) {
                                    for wt in all {
                                        if (wt.path == path || wt.path == target_canon)
                                            && wt_hub
                                                .workspaces
                                                .remove_worktree(&wt.id)
                                                .unwrap_or(false)
                                        {
                                            removed = true;
                                        }
                                    }
                                }
                                json!({"ok": true, "removed": removed}).to_string()
                            } else {
                                json!({"error": "missing worktree id or path"}).to_string()
                            }
                        }
                        _ => json!({"error": format!("unknown worktreeHub action `{action}`")}).to_string(),
                    }
                })
                .map_err(|e| RpcError::internal(e.to_string()))?,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;

        globals
            .set("KovaHost", host_obj)
            .map_err(|e| RpcError::internal(e.to_string()))?;

        // Evaluate the module script.
        js_ctx.eval::<(), _>(script_src).map_err(|e| {
            let msg = format_js_exception(&js_ctx, e);
            if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
                RpcError::timeout(format!(
                    "L2 module `{}` timed out after {timeout_ms}ms",
                    module.manifest.id
                ))
            } else {
                RpcError::internal(format!(
                    "L2 module `{}` script error: {msg}",
                    module.manifest.id
                ))
            }
        })?;

        let ctx_payload = json!({
            "moduleId": module.manifest.id,
            "scope": scope,
            "params": params,
        });
        let input_json = serde_json::to_string(&ctx_payload).unwrap_or_else(|_| "{}".into());

        // Invoke exported global handler function and serialize its return value to JSON.
        let wrapper = format!(
            "(function(handlerName, rawInput) {{\n\
               const fn = globalThis[handlerName];\n\
               if (typeof fn !== 'function') {{\n\
                 throw new Error('handler not found: ' + handlerName);\n\
               }}\n\
               const out = fn(JSON.parse(rawInput));\n\
               return JSON.stringify(out === undefined ? null : out);\n\
             }})({}, {})",
            serde_json::to_string(handler_name).unwrap(),
            serde_json::to_string(&input_json).unwrap()
        );

        let raw_out: String = js_ctx.eval(wrapper).map_err(|e| {
            let msg = format_js_exception(&js_ctx, e);
            if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
                RpcError::timeout(format!(
                    "L2 module `{}` handler `{handler_name}` timed out after {timeout_ms}ms",
                    module.manifest.id
                ))
            } else if msg.to_ascii_lowercase().contains("out of memory") {
                RpcError::conflict(format!(
                    "L2 module `{}` exceeded sandbox memory limit ({max_mem_mb} MiB)",
                    module.manifest.id
                ))
            } else {
                RpcError::internal(format!(
                    "L2 module `{}` handler `{handler_name}` failed: {msg}",
                    module.manifest.id
                ))
            }
        })?;

        Ok(raw_out)
    });

    let raw = result?;
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
    Ok(host_ctx.security.redactor.redact_json(&parsed))
}

fn format_js_exception(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if matches!(err, rquickjs::Error::Exception) {
        let exc = ctx.catch();
        if let Some(ex) = exc.as_exception() {
            return ex.message().unwrap_or_else(|| format!("{ex:?}"));
        }
        return format!("{exc:?}");
    }
    err.to_string()
}
