pub mod l1;
pub mod l2_quickjs;
pub mod l3_sidecar;
pub mod registry;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use kova_protocol::manifest::{DetectionMatch, ModuleInfo, ModuleRuntimeTier};
use kova_protocol::mcp::DynamicMcpTool;
use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{ConnectionRecord, EnvTier, ExecutionScope};
use kova_protocol::security::{Capability, RiskLevel};
use kova_protocol::telemetry::KernelEvent;
use serde_json::{json, Value};

use crate::dag::service::ServiceManager;
use crate::host::l1::{execute_l1_task, run_detectors};
use crate::host::l2_quickjs::{invoke_l2_handler, L2HostContext};
use crate::host::l3_sidecar::{default_modules_dir, L3SidecarManager};
use crate::host::registry::{LoadedModule, ModuleRegistry};
use crate::hub::workspace::resolve_sandboxed_path;
use crate::hub::HubEngine;
use crate::security::gate::{GateContext, GateDecision, SafetyGate};
use crate::security::SecurityEngine;
use crate::session::query::{collect_secret_placeholders_from_map, QueryDriverRouter};
use crate::storage::KernelStorage;
use crate::telemetry::TelemetryEngine;

/// P6 · 3-Tier Module Host coordinating L1 declarative, L2 QuickJS, and L3 stdio Sidecar modules
/// across all 8 contribution points and dynamic MCP routing.
pub struct ModuleHost {
    kova_home: PathBuf,
    pub registry: Arc<ModuleRegistry>,
    pub sidecars: Arc<L3SidecarManager>,
    hub: Arc<HubEngine>,
    services: Arc<ServiceManager>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
}

impl ModuleHost {
    pub fn new(
        kova_home: &Path,
        extra_module_dirs: Vec<PathBuf>,
        storage: Arc<KernelStorage>,
        hub: Arc<HubEngine>,
        services: Arc<ServiceManager>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
    ) -> Result<Self, RpcError> {
        let mut dirs = vec![default_modules_dir(kova_home)];
        for d in extra_module_dirs {
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }

        let registry = Arc::new(ModuleRegistry::new(
            dirs,
            Arc::clone(&storage),
            Arc::clone(&telemetry.diagnostics),
        ));
        let _ = registry.discover_all()?;

        let sidecars = Arc::new(L3SidecarManager::new(
            storage,
            Arc::clone(&security),
            Arc::clone(&telemetry),
        ));

        Ok(Self {
            kova_home: kova_home.to_path_buf(),
            registry,
            sidecars,
            hub,
            services,
            security,
            telemetry,
        })
    }

    fn l2_context(&self) -> L2HostContext {
        L2HostContext {
            kova_home: self.kova_home.clone(),
            hub: Arc::clone(&self.hub),
            services: Arc::clone(&self.services),
            registry: Arc::clone(&self.registry),
            sidecars: Arc::clone(&self.sidecars),
            security: Arc::clone(&self.security),
            telemetry: Arc::clone(&self.telemetry),
        }
    }

    pub async fn list_modules(&self) -> Vec<ModuleInfo> {
        let loaded = self.registry.list_loaded();
        let mut out = Vec::with_capacity(loaded.len());
        for m in loaded {
            let running = self.sidecars.is_running(&m.manifest.id).await;
            out.push(self.registry.to_module_info(&m, running));
        }
        out
    }

    pub async fn inspect_module(&self, module_id: &str) -> Result<ModuleInfo, RpcError> {
        let m = self
            .registry
            .get(module_id)
            .ok_or_else(|| RpcError::not_found(format!("module `{module_id}` not found")))?;
        let running = self.sidecars.is_running(module_id).await;
        Ok(self.registry.to_module_info(&m, running))
    }

    pub async fn set_enabled(
        &self,
        module_id: &str,
        enabled: bool,
    ) -> Result<ModuleInfo, RpcError> {
        let updated = self.registry.set_enabled(module_id, enabled)?;
        if !enabled {
            self.sidecars.stop_module(module_id).await;
        }
        self.telemetry.event_bus.emit(
            ExecutionScope::global(),
            KernelEvent::ModuleStateChanged {
                module_id: module_id.to_string(),
                enabled,
            },
        );
        let running = self.sidecars.is_running(module_id).await;
        Ok(self.registry.to_module_info(&updated, running))
    }

    pub fn detect_workspace(&self, workspace_root: &Path) -> Vec<DetectionMatch> {
        let loaded = self.registry.list_loaded();
        run_detectors(&loaded, workspace_root)
    }

    /// Invokes a task declared by a module across L1, L2, or L3 runtime tiers under SafetyGate.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_task(
        &self,
        caller: ClientKind,
        module_id: &str,
        task_id: &str,
        scope: ExecutionScope,
        env_tier: EnvTier,
        input: Value,
        approval_id: Option<&str>,
    ) -> Result<Value, RpcError> {
        let started = Instant::now();
        let module = self
            .registry
            .get(module_id)
            .ok_or_else(|| RpcError::not_found(format!("module `{module_id}` not found")))?;
        if !module.enabled {
            return Err(RpcError::conflict(format!(
                "module `{module_id}` is disabled"
            )));
        }

        let task = module
            .manifest
            .contributions
            .tasks
            .iter()
            .find(|t| t.id == task_id)
            .cloned()
            .ok_or_else(|| {
                RpcError::not_found(format!(
                    "task `{task_id}` not found in module `{module_id}`"
                ))
            })?;

        let (effective_env, mcp_prod_read, enriched_input) =
            self.enrich_connection_context(&module, env_tier, input)?;

        let target = format!("module:{module_id}:{task_id}");
        self.enforce_gate(
            caller,
            &scope,
            "module.runTask",
            &target,
            effective_env,
            task.risk,
            &task.name,
            mcp_prod_read,
            approval_id,
        )?;

        let ws_dir = self.hub.workspaces.resolve_scope_dir(&scope)?;
        let res = match module.manifest.runtime {
            ModuleRuntimeTier::L1Declarative => {
                execute_l1_task(
                    &module,
                    &task,
                    &scope,
                    ws_dir.as_deref(),
                    &enriched_input,
                    &self.security,
                    &self.telemetry,
                )
                .await
            }
            ModuleRuntimeTier::L2QuickJs => {
                let handler = task.handler.unwrap_or_else(|| task.id.clone());
                invoke_l2_handler(
                    module,
                    handler,
                    scope.clone(),
                    ws_dir,
                    enriched_input,
                    self.l2_context(),
                )
                .await
            }
            ModuleRuntimeTier::L3Sidecar => {
                let handler = task.handler.unwrap_or_else(|| task.id.clone());
                let payload = self.enrich_sidecar_params(enriched_input, ws_dir.as_deref());
                self.sidecars
                    .invoke(
                        &module,
                        &handler,
                        scope.clone(),
                        payload,
                        effective_env,
                        task.risk,
                    )
                    .await
            }
        };

        let _ = self.security.audit.record(
            caller.as_str(),
            caller,
            scope.clone(),
            "module.runTask",
            &target,
            effective_env,
            task.risk,
            if res.is_ok() { "ok" } else { "failed" },
            started.elapsed().as_millis() as u64,
            None,
            None,
        );

        let mut val = res?;
        self.register_returned_artifacts(&scope, &target, &mut val);
        Ok(val)
    }

    /// Invokes a registered read-only `previewer` returning standardized `RenderIr`.
    pub async fn preview(
        &self,
        scope: ExecutionScope,
        target_path: &str,
        mime: Option<&str>,
    ) -> Result<RenderIr, RpcError> {
        let ext = Path::new(target_path).extension().and_then(|s| s.to_str());
        let (module, prev) = self.registry.find_previewer(mime, ext).ok_or_else(|| {
            RpcError::not_found(format!(
                "no enabled previewer found for path `{target_path}` (mime={mime:?})"
            ))
        })?;
        let ws_dir = self.hub.workspaces.resolve_scope_dir(&scope)?;
        let params = json!({
            "path": target_path,
            "mime": mime,
        });
        let val = match module.manifest.runtime {
            ModuleRuntimeTier::L2QuickJs => {
                invoke_l2_handler(
                    module,
                    prev.handler,
                    scope.clone(),
                    ws_dir.clone(),
                    params,
                    self.l2_context(),
                )
                .await?
            }
            ModuleRuntimeTier::L3Sidecar => {
                let payload = self.enrich_sidecar_params(params, ws_dir.as_deref());
                self.sidecars
                    .invoke(
                        &module,
                        &prev.handler,
                        scope.clone(),
                        payload,
                        EnvTier::Local,
                        RiskLevel::Read,
                    )
                    .await?
            }
            ModuleRuntimeTier::L1Declarative => {
                return Err(RpcError::invalid_params(
                    "L1 declarative modules cannot host programmatic previewers",
                ));
            }
        };
        let ir = serde_json::from_value::<RenderIr>(val)
            .map_err(|e| RpcError::internal(format!("previewer returned invalid RenderIr: {e}")))?;
        self.resolve_safe_html_bridge(ir, &scope, ws_dir.as_deref(), target_path)
    }

    /// Invokes a registered zero-pollution `differ` returning standardized `RenderIr`.
    pub async fn diff(
        &self,
        scope: ExecutionScope,
        left: Value,
        right: Value,
        mime: Option<&str>,
        ext: Option<&str>,
    ) -> Result<RenderIr, RpcError> {
        let (module, differ) = self.registry.find_differ(mime, ext).ok_or_else(|| {
            RpcError::not_found(format!(
                "no enabled differ found for mime={mime:?}, ext={ext:?}"
            ))
        })?;
        let ws_dir = self.hub.workspaces.resolve_scope_dir(&scope)?;
        let params = json!({
            "left": left,
            "right": right,
            "mime": mime,
            "ext": ext,
        });
        let val = match module.manifest.runtime {
            ModuleRuntimeTier::L2QuickJs => {
                invoke_l2_handler(
                    module,
                    differ.handler,
                    scope,
                    ws_dir,
                    params,
                    self.l2_context(),
                )
                .await?
            }
            ModuleRuntimeTier::L3Sidecar => {
                let payload = self.enrich_sidecar_params(params, ws_dir.as_deref());
                self.sidecars
                    .invoke(
                        &module,
                        &differ.handler,
                        scope,
                        payload,
                        EnvTier::Local,
                        RiskLevel::Read,
                    )
                    .await?
            }
            ModuleRuntimeTier::L1Declarative => {
                return Err(RpcError::invalid_params(
                    "L1 declarative modules cannot host programmatic differs",
                ));
            }
        };
        serde_json::from_value::<RenderIr>(val)
            .map_err(|e| RpcError::internal(format!("differ returned invalid RenderIr: {e}")))
    }

    pub fn list_dynamic_mcp_tools(&self) -> Vec<DynamicMcpTool> {
        self.registry.list_dynamic_mcp_tools()
    }

    /// Invokes a dynamically registered module MCP tool under SafetyGate, audit, and budget rules.
    pub async fn call_dynamic_mcp_tool(
        &self,
        caller: ClientKind,
        tool_name: &str,
        scope: ExecutionScope,
        args: Value,
        approval_id: Option<&str>,
    ) -> Result<(Value, usize), RpcError> {
        let started = Instant::now();
        let (module, handler, risk, max_bytes) = self.registry.resolve_mcp_tool(tool_name)?;
        let (effective_env, mcp_prod_read, enriched_args) =
            self.enrich_connection_context(&module, EnvTier::Local, args)?;

        let target = format!("mcp:{tool_name}");
        self.enforce_gate(
            caller,
            &scope,
            "mcp.tools.call",
            &target,
            effective_env,
            risk,
            &format!("Invoke module MCP tool `{tool_name}`"),
            mcp_prod_read,
            approval_id,
        )?;

        let ws_dir = self.hub.workspaces.resolve_scope_dir(&scope)?;
        let res = match module.manifest.runtime {
            ModuleRuntimeTier::L2QuickJs => {
                invoke_l2_handler(
                    module,
                    handler,
                    scope.clone(),
                    ws_dir,
                    enriched_args,
                    self.l2_context(),
                )
                .await
            }
            ModuleRuntimeTier::L3Sidecar => {
                let payload = self.enrich_sidecar_params(enriched_args, ws_dir.as_deref());
                self.sidecars
                    .invoke(
                        &module,
                        &handler,
                        scope.clone(),
                        payload,
                        effective_env,
                        risk,
                    )
                    .await
            }
            ModuleRuntimeTier::L1Declarative => {
                let task = module
                    .manifest
                    .contributions
                    .tasks
                    .iter()
                    .find(|t| t.id == handler)
                    .cloned()
                    .ok_or_else(|| {
                        RpcError::not_found(format!(
                            "L1 MCP tool handler `{handler}` not mapped to a task"
                        ))
                    })?;
                execute_l1_task(
                    &module,
                    &task,
                    &scope,
                    ws_dir.as_deref(),
                    &enriched_args,
                    &self.security,
                    &self.telemetry,
                )
                .await
            }
        };

        let _ = self.security.audit.record(
            caller.as_str(),
            caller,
            scope,
            "mcp.tools.call",
            &target,
            effective_env,
            risk,
            if res.is_ok() { "ok" } else { "failed" },
            started.elapsed().as_millis() as u64,
            None,
            None,
        );

        let val = res?;
        Ok((self.security.redactor.redact_json(&val), max_bytes))
    }

    pub async fn shutdown(&self) {
        self.sidecars.shutdown_all().await;
    }

    fn enrich_sidecar_params(&self, mut params: Value, ws_dir: Option<&Path>) -> Value {
        let preview_cache = self.kova_home.join("preview_cache");
        let _ = std::fs::create_dir_all(&preview_cache);
        let host_meta = json!({
            "workspaceRoot": ws_dir.map(|p| p.to_string_lossy().into_owned()),
            "kovaHome": self.kova_home.to_string_lossy(),
            "previewCacheDir": preview_cache.to_string_lossy(),
        });
        if let Some(obj) = params.as_object_mut() {
            obj.insert("_host".to_string(), host_meta);
            params
        } else {
            json!({
                "value": params,
                "_host": host_meta,
            })
        }
    }

    /// Resolves `connectionId` for capability-authorized `QueryDriver` modules so dynamic MCP
    /// tools and module tasks honor connection `EnvTier` locks, `mcp_authorized_prod_read`, and
    /// zero-plaintext Vault secret injection without duplicating connection lookup logic.
    fn enrich_connection_context(
        &self,
        module: &LoadedModule,
        default_env: EnvTier,
        mut params: Value,
    ) -> Result<(EnvTier, bool, Value), RpcError> {
        let conn_id = params
            .get("connectionId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let Some(cid) = conn_id else {
            return Ok((default_env, false, params));
        };
        if !module
            .granted_capabilities
            .contains(&Capability::QueryDriver)
        {
            return Ok((default_env, false, params));
        }

        let conn = self
            .hub
            .connections
            .get(&cid)?
            .ok_or_else(|| RpcError::not_found(format!("connection `{cid}` not found")))?;

        let effective_env = default_env.max(conn.env_tier);
        let mcp_prod_read = conn.mcp_authorized_prod_read;

        let secrets = if module.granted_capabilities.contains(&Capability::SecretUse) {
            self.resolve_connection_secrets(&conn)?
        } else {
            BTreeMap::new()
        };

        if let Some(obj) = params.as_object_mut() {
            obj.insert(
                "connection".to_string(),
                serde_json::to_value(&conn).unwrap(),
            );
            obj.insert(
                "secrets".to_string(),
                serde_json::to_value(&secrets).unwrap(),
            );
        }
        Ok((effective_env, mcp_prod_read, params))
    }

    fn resolve_connection_secrets(
        &self,
        conn: &ConnectionRecord,
    ) -> Result<BTreeMap<String, String>, RpcError> {
        let mut keys = conn.secret_refs.clone();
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

    /// Rewrites abstract `kova-bridge://` URLs returned inside `RenderIr::SafeHtml` into signed
    /// localhost-only `127.0.0.1` PreviewBridge URLs without exposing the 256-bit bridge token to modules.
    fn resolve_safe_html_bridge(
        &self,
        ir: RenderIr,
        scope: &ExecutionScope,
        ws_dir: Option<&Path>,
        requested_path: &str,
    ) -> Result<RenderIr, RpcError> {
        let RenderIr::SafeHtml {
            title,
            preview_url,
            mime,
            sandbox_flags,
        } = ir
        else {
            return Ok(ir);
        };

        if let Some(rel) = preview_url.strip_prefix("kova-bridge://workspace/") {
            if let ExecutionScope::Project { project_id } = scope {
                if let Some(root) = ws_dir {
                    let _ = resolve_sandboxed_path(root, rel)?;
                    return Ok(RenderIr::SafeHtml {
                        title,
                        preview_url: self.hub.preview_bridge.workspace_file_url(project_id, rel),
                        mime,
                        sandbox_flags,
                    });
                }
            }
            if let Some(root) = ws_dir {
                let target = resolve_sandboxed_path(root, rel)?;
                let art = self.hub.artifacts.register(
                    scope.clone(),
                    "preview-asset",
                    &mime,
                    &target,
                    "module.preview",
                    BTreeMap::new(),
                )?;
                return Ok(RenderIr::SafeHtml {
                    title,
                    preview_url: self.hub.preview_bridge.artifact_url(&art.id),
                    mime,
                    sandbox_flags,
                });
            }
        } else if let Some(raw_file) = preview_url.strip_prefix("kova-bridge://file/") {
            let candidate = Path::new(raw_file);
            let canonical = std::fs::canonicalize(candidate).map_err(|e| {
                RpcError::not_found(format!("preview asset `{raw_file}` unavailable: {e}"))
            })?;

            let preview_cache = self.kova_home.join("preview_cache");
            let in_cache = std::fs::canonicalize(&preview_cache)
                .map(|c| canonical.starts_with(&c))
                .unwrap_or(false);
            let in_ws = ws_dir
                .and_then(|r| std::fs::canonicalize(r).ok())
                .map(|r| canonical.starts_with(&r))
                .unwrap_or(false);
            let matches_requested = std::fs::canonicalize(requested_path)
                .map(|req| req == canonical)
                .unwrap_or(false);

            if !in_cache && !in_ws && !matches_requested {
                return Err(RpcError::unauthorized(
                    "preview bridge asset path escapes authorized scope",
                ));
            }

            let art = self.hub.artifacts.register(
                scope.clone(),
                "preview-asset",
                &mime,
                &canonical,
                "module.preview",
                BTreeMap::new(),
            )?;
            return Ok(RenderIr::SafeHtml {
                title,
                preview_url: self.hub.preview_bridge.artifact_url(&art.id),
                mime,
                sandbox_flags,
            });
        }

        Ok(RenderIr::SafeHtml {
            title,
            preview_url,
            mime,
            sandbox_flags,
        })
    }

    /// Registers files declared in a module task's generic `registerArtifacts` array into P3 ArtifactRegistry.
    fn register_returned_artifacts(
        &self,
        scope: &ExecutionScope,
        producer_op_id: &str,
        result: &mut Value,
    ) {
        let Some(obj) = result.as_object_mut() else {
            return;
        };
        let Some(specs) = obj
            .get("registerArtifacts")
            .and_then(|v| v.as_array())
            .cloned()
        else {
            return;
        };

        let mut registered = Vec::new();
        for item in specs {
            let Some(path_str) = item.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let kind = item
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("module-output");
            let mime = item
                .get("mime")
                .and_then(|v| v.as_str())
                .unwrap_or("application/octet-stream");
            let meta: BTreeMap<String, Value> = item
                .get("metadata")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if let Ok(rec) = self.hub.artifacts.register(
                scope.clone(),
                kind,
                mime,
                Path::new(path_str),
                producer_op_id,
                meta,
            ) {
                let preview_url = self.hub.preview_bridge.artifact_url(&rec.id);
                let mut val = serde_json::to_value(&rec).unwrap_or_else(|_| json!({}));
                if let Some(m) = val.as_object_mut() {
                    m.insert("previewUrl".to_string(), json!(preview_url));
                }
                registered.push(val);
            }
        }
        obj.insert("registeredArtifacts".to_string(), Value::Array(registered));
    }

    #[allow(clippy::too_many_arguments)]
    fn enforce_gate(
        &self,
        caller: ClientKind,
        scope: &ExecutionScope,
        action: &str,
        target: &str,
        env_tier: EnvTier,
        risk: RiskLevel,
        summary: &str,
        mcp_authorized_prod_read: bool,
        approval_id: Option<&str>,
    ) -> Result<(), RpcError> {
        let digest = SafetyGate::compute_intent_digest(action, target, env_tier, risk, None);
        let has_valid_approval = self.security.gate.verify_approval(approval_id, &digest)?;
        let decision = self.security.gate.evaluate(&GateContext {
            caller,
            env_tier,
            risk,
            session_unlocked: !env_tier.is_read_only_default(),
            in_explicit_tx: true,
            allow_prod_destructive: false,
            mcp_authorized_prod_read,
            has_valid_approval,
        });

        match decision {
            GateDecision::Allow => Ok(()),
            GateDecision::RequireApproval { reason } => {
                let req = self.security.gate.create_approval(
                    caller,
                    scope.clone(),
                    action,
                    target,
                    env_tier,
                    risk,
                    summary,
                    None,
                )?;
                self.telemetry.event_bus.emit(
                    scope.clone(),
                    KernelEvent::ApprovalCreated {
                        request: req.clone(),
                    },
                );
                Err(RpcError::approval_required(reason, req.approval_id))
            }
            GateDecision::ReadOnlyLocked { reason } => Err(RpcError::read_only_locked(reason)),
            GateDecision::Deny { reason } => Err(RpcError::unauthorized(reason)),
        }
    }
}

impl QueryDriverRouter for ModuleHost {
    fn invoke_driver<'a>(
        &'a self,
        driver_id: &'a str,
        method: &'a str,
        params: Value,
        env_tier: EnvTier,
        risk: RiskLevel,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
        Box::pin(async move {
            let module = self.registry.find_query_driver(driver_id)?;
            match module.manifest.runtime {
                ModuleRuntimeTier::L3Sidecar => {
                    let payload = self.enrich_sidecar_params(params, None);
                    self.sidecars
                        .invoke(
                            &module,
                            method,
                            ExecutionScope::global(),
                            payload,
                            env_tier,
                            risk,
                        )
                        .await
                }
                ModuleRuntimeTier::L2QuickJs => {
                    let fn_name = method.replace('.', "_");
                    invoke_l2_handler(
                        module,
                        fn_name,
                        ExecutionScope::global(),
                        None,
                        params,
                        self.l2_context(),
                    )
                    .await
                }
                ModuleRuntimeTier::L1Declarative => Err(RpcError::invalid_params(format!(
                    "query driver `{driver_id}` cannot run on L1 declarative tier"
                ))),
            }
        })
    }
}
