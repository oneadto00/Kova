use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use kova_protocol::manifest::{
    DifferContribution, ModuleInfo, ModuleManifest, ModuleRuntimeTier, PreviewerContribution,
};
use kova_protocol::mcp::{DynamicMcpTool, MCP_BUDGET_ACTION};
use kova_protocol::rpc::RpcError;
use kova_protocol::security::Capability;

use crate::storage::KernelStorage;
use crate::telemetry::diagnostics::DiagnosticBus;

/// Loaded module descriptor combining parsed manifest, root directory, granted capabilities, and state.
#[derive(Debug, Clone)]
pub struct LoadedModule {
    pub manifest: ModuleManifest,
    pub root_dir: PathBuf,
    pub enabled: bool,
    pub granted_capabilities: HashSet<Capability>,
    pub last_error: Option<String>,
}

impl LoadedModule {
    pub fn require_capability(&self, cap: Capability) -> Result<(), RpcError> {
        if self.granted_capabilities.contains(&cap) {
            Ok(())
        } else {
            Err(RpcError::unauthorized(format!(
                "module `{}` does not hold required capability `{cap:?}`",
                self.manifest.id
            )))
        }
    }
}

/// Discovers, validates, capability-intersects, and indexes modules across all 8 contribution points.
pub struct ModuleRegistry {
    search_dirs: RwLock<Vec<PathBuf>>,
    host_allowed_caps: HashSet<Capability>,
    modules: RwLock<HashMap<String, LoadedModule>>,
    storage: Arc<KernelStorage>,
    diagnostics: Arc<DiagnosticBus>,
}

impl ModuleRegistry {
    pub fn new(
        initial_dirs: Vec<PathBuf>,
        storage: Arc<KernelStorage>,
        diagnostics: Arc<DiagnosticBus>,
    ) -> Self {
        let host_allowed_caps = [
            Capability::FsRead,
            Capability::FsWriteScoped,
            Capability::ExecRegistered,
            Capability::ExecArbitrary,
            Capability::ServiceRegister,
            Capability::QueryDriver,
            Capability::NetLocal,
            Capability::NetExternal,
            Capability::SecretUse,
            Capability::McpExpose,
        ]
        .into_iter()
        .collect();

        Self {
            search_dirs: RwLock::new(initial_dirs),
            host_allowed_caps,
            modules: RwLock::new(HashMap::new()),
            storage,
            diagnostics,
        }
    }

    /// Adds an extra module search directory and reloads modules.
    pub fn add_search_dir(&self, dir: PathBuf) -> Result<Vec<String>, RpcError> {
        {
            let mut dirs = self.search_dirs.write().unwrap();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        self.discover_all()
    }

    /// Scans all configured search directories for `module.toml` or `module.json` manifests.
    pub fn discover_all(&self) -> Result<Vec<String>, RpcError> {
        let dirs = self.search_dirs.read().unwrap().clone();
        let mut discovered_ids = Vec::new();

        for base in dirs {
            if !base.is_dir() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&base) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                if let Some(id) = self.load_module_dir(&path)? {
                    discovered_ids.push(id);
                }
            }
        }

        discovered_ids.sort();
        Ok(discovered_ids)
    }

    /// Loads a single module directory containing `module.toml` or `module.json`.
    pub fn load_module_dir(&self, dir: &Path) -> Result<Option<String>, RpcError> {
        let toml_path = dir.join("module.toml");
        let json_path = dir.join("module.json");

        let manifest = if toml_path.is_file() {
            let raw = std::fs::read_to_string(&toml_path).map_err(|e| {
                RpcError::invalid_params(format!("failed reading {}: {e}", toml_path.display()))
            })?;
            toml::from_str::<ModuleManifest>(&raw).map_err(|e| {
                RpcError::invalid_params(format!("invalid manifest {}: {e}", toml_path.display()))
            })?
        } else if json_path.is_file() {
            let raw = std::fs::read_to_string(&json_path).map_err(|e| {
                RpcError::invalid_params(format!("failed reading {}: {e}", json_path.display()))
            })?;
            serde_json::from_str::<ModuleManifest>(&raw).map_err(|e| {
                RpcError::invalid_params(format!("invalid manifest {}: {e}", json_path.display()))
            })?
        } else {
            return Ok(None);
        };

        validate_manifest(&manifest, dir)?;

        let granted_capabilities: HashSet<Capability> = manifest
            .capabilities
            .iter()
            .copied()
            .filter(|c| self.host_allowed_caps.contains(c))
            .collect();

        let enabled = self
            .storage
            .get_module_enabled(&manifest.id)?
            .unwrap_or(true);

        let id = manifest.id.clone();
        let loaded = LoadedModule {
            manifest: manifest.clone(),
            root_dir: std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()),
            enabled,
            granted_capabilities,
            last_error: None,
        };

        if enabled {
            self.diagnostics.register_module_contributions(
                &id,
                &manifest.contributions.diagnostics,
                &manifest.contributions.remediators,
            );
        } else {
            self.diagnostics.unregister_module(&id);
        }

        self.modules.write().unwrap().insert(id.clone(), loaded);
        Ok(Some(id))
    }

    pub fn set_enabled(&self, module_id: &str, enabled: bool) -> Result<LoadedModule, RpcError> {
        self.storage.set_module_enabled(module_id, enabled)?;
        let mut guard = self.modules.write().unwrap();
        let module = guard
            .get_mut(module_id)
            .ok_or_else(|| RpcError::not_found(format!("module `{module_id}` not found")))?;
        module.enabled = enabled;
        if enabled {
            self.diagnostics.register_module_contributions(
                module_id,
                &module.manifest.contributions.diagnostics,
                &module.manifest.contributions.remediators,
            );
        } else {
            self.diagnostics.unregister_module(module_id);
        }
        Ok(module.clone())
    }

    pub fn get(&self, module_id: &str) -> Option<LoadedModule> {
        self.modules.read().unwrap().get(module_id).cloned()
    }

    pub fn list_loaded(&self) -> Vec<LoadedModule> {
        let mut out: Vec<LoadedModule> = self.modules.read().unwrap().values().cloned().collect();
        out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        out
    }

    pub fn to_module_info(&self, m: &LoadedModule, running_sidecar: bool) -> ModuleInfo {
        ModuleInfo {
            manifest: m.manifest.clone(),
            enabled: m.enabled,
            root_dir: m.root_dir.to_string_lossy().into_owned(),
            running_sidecar,
            last_error: m.last_error.clone(),
        }
    }

    /// Finds the enabled module providing `driver_id` (verifying `Capability::QueryDriver`).
    pub fn find_query_driver(&self, driver_id: &str) -> Result<LoadedModule, RpcError> {
        let guard = self.modules.read().unwrap();
        for m in guard.values() {
            if !m.enabled {
                continue;
            }
            if m.manifest
                .contributions
                .query_drivers
                .iter()
                .any(|d| d.driver_id == driver_id)
            {
                m.require_capability(Capability::QueryDriver)?;
                return Ok(m.clone());
            }
        }
        Err(RpcError::not_found(format!(
            "no enabled module registered query driver `{driver_id}`"
        )))
    }

    /// Finds an enabled previewer matching MIME type or file extension deterministically
    /// (exact MIME/extension match beats wildcard `"*"`).
    pub fn find_previewer(
        &self,
        mime: Option<&str>,
        ext: Option<&str>,
    ) -> Option<(LoadedModule, PreviewerContribution)> {
        let guard = self.modules.read().unwrap();
        let mut modules: Vec<&LoadedModule> = guard.values().filter(|m| m.enabled).collect();
        modules.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));

        let mut wildcard_fallback: Option<(LoadedModule, PreviewerContribution)> = None;
        for m in modules {
            for prev in &m.manifest.contributions.previewers {
                let exact_mime =
                    mime.is_some_and(|mt| prev.mime_types.iter().any(|x| x != "*" && x == mt));
                let exact_ext = ext.is_some_and(|ex| {
                    prev.extensions.iter().any(|x| {
                        x != "*"
                            && x.trim_start_matches('.')
                                .eq_ignore_ascii_case(ex.trim_start_matches('.'))
                    })
                });
                if exact_mime || exact_ext {
                    return Some((m.clone(), prev.clone()));
                }
                if wildcard_fallback.is_none()
                    && (prev.mime_types.iter().any(|x| x == "*")
                        || prev.extensions.iter().any(|x| x == "*"))
                {
                    wildcard_fallback = Some((m.clone(), prev.clone()));
                }
            }
        }
        wildcard_fallback
    }

    /// Finds an enabled differ matching MIME type or file extension deterministically.
    pub fn find_differ(
        &self,
        mime: Option<&str>,
        ext: Option<&str>,
    ) -> Option<(LoadedModule, DifferContribution)> {
        self.find_differ_excluding(mime, ext, None)
    }

    /// Finds an enabled differ matching MIME type or extension while optionally excluding one module
    /// (prevents self-recursion during zero-coupling cross-module differ delegation).
    pub fn find_differ_excluding(
        &self,
        mime: Option<&str>,
        ext: Option<&str>,
        exclude_module_id: Option<&str>,
    ) -> Option<(LoadedModule, DifferContribution)> {
        let guard = self.modules.read().unwrap();
        let mut modules: Vec<&LoadedModule> = guard
            .values()
            .filter(|m| m.enabled && exclude_module_id.is_none_or(|ex| m.manifest.id != ex))
            .collect();
        modules.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));

        let mut wildcard_fallback: Option<(LoadedModule, DifferContribution)> = None;
        for m in modules {
            for diff in &m.manifest.contributions.differs {
                let exact_mime =
                    mime.is_some_and(|mt| diff.mime_types.iter().any(|x| x != "*" && x == mt));
                let exact_ext = ext.is_some_and(|ex| {
                    diff.extensions.iter().any(|x| {
                        x != "*"
                            && x.trim_start_matches('.')
                                .eq_ignore_ascii_case(ex.trim_start_matches('.'))
                    })
                });
                if exact_mime || exact_ext {
                    return Some((m.clone(), diff.clone()));
                }
                if wildcard_fallback.is_none()
                    && (diff.mime_types.iter().any(|x| x == "*")
                        || diff.extensions.iter().any(|x| x == "*"))
                {
                    wildcard_fallback = Some((m.clone(), diff.clone()));
                }
            }
        }
        wildcard_fallback
    }

    /// Collects all dynamic MCP tools from enabled modules possessing `Capability::McpExpose`.
    pub fn list_dynamic_mcp_tools(&self) -> Vec<DynamicMcpTool> {
        let guard = self.modules.read().unwrap();
        let mut tools = Vec::new();
        for m in guard.values() {
            if !m.enabled || !m.granted_capabilities.contains(&Capability::McpExpose) {
                continue;
            }
            for t in &m.manifest.contributions.mcp_tools {
                let namespaced = format!("{}__{}", m.manifest.id.replace('-', "_"), t.name);
                tools.push(DynamicMcpTool {
                    name: namespaced,
                    module_id: m.manifest.id.clone(),
                    description: t.description.clone(),
                    risk: t.risk,
                    input_schema: if t.input_schema.is_object() {
                        t.input_schema.clone()
                    } else {
                        serde_json::json!({ "type": "object", "properties": {} })
                    },
                    max_output_bytes: t.max_output_bytes.unwrap_or(MCP_BUDGET_ACTION),
                });
            }
        }
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools
    }

    /// Resolves a dynamic namespaced MCP tool name back to `(LoadedModule, handler, risk, max_output_bytes)`.
    pub fn resolve_mcp_tool(
        &self,
        namespaced_name: &str,
    ) -> Result<
        (
            LoadedModule,
            String,
            kova_protocol::security::RiskLevel,
            usize,
        ),
        RpcError,
    > {
        let guard = self.modules.read().unwrap();
        for m in guard.values() {
            if !m.enabled || !m.granted_capabilities.contains(&Capability::McpExpose) {
                continue;
            }
            for t in &m.manifest.contributions.mcp_tools {
                let candidate = format!("{}__{}", m.manifest.id.replace('-', "_"), t.name);
                if candidate == namespaced_name || t.name == namespaced_name {
                    return Ok((
                        m.clone(),
                        t.handler.clone(),
                        t.risk,
                        t.max_output_bytes.unwrap_or(MCP_BUDGET_ACTION),
                    ));
                }
            }
        }
        Err(RpcError::not_found(format!(
            "dynamic MCP tool `{namespaced_name}` not found"
        )))
    }
}

fn validate_manifest(manifest: &ModuleManifest, dir: &Path) -> Result<(), RpcError> {
    if manifest.id.trim().is_empty()
        || !manifest
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(RpcError::invalid_params(format!(
            "invalid module id `{}`",
            manifest.id
        )));
    }
    if manifest.version.trim().is_empty() {
        return Err(RpcError::invalid_params(format!(
            "module `{}` missing version",
            manifest.id
        )));
    }
    match manifest.runtime {
        ModuleRuntimeTier::L1Declarative => {}
        ModuleRuntimeTier::L2QuickJs => {
            let entry = manifest.runtime_config.entry.as_deref().ok_or_else(|| {
                RpcError::invalid_params(format!(
                    "L2 QuickJS module `{}` missing runtimeConfig.entry",
                    manifest.id
                ))
            })?;
            let script = dir.join(entry);
            if !script.is_file() {
                return Err(RpcError::invalid_params(format!(
                    "L2 QuickJS entry `{}` does not exist",
                    script.display()
                )));
            }
        }
        ModuleRuntimeTier::L3Sidecar => {
            if manifest
                .runtime_config
                .entry
                .as_deref()
                .unwrap_or("")
                .is_empty()
            {
                return Err(RpcError::invalid_params(format!(
                    "L3 Sidecar module `{}` missing runtimeConfig.entry",
                    manifest.id
                )));
            }
        }
    }
    Ok(())
}
