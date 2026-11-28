pub mod convert;
pub mod diagnostics;
pub mod error;
pub mod events;
pub mod exec;
pub mod fs;
pub mod hardware;
pub mod ipc;
pub mod module;
pub mod platform;
pub mod preview;
pub mod project;
pub mod pty;
pub mod service;
pub mod storage;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use convert::{
    ConvertItemResult, ConvertRequest, ConvertResponse, ToolchainInfo, TranspileRequest,
    TranspileResponse,
};
pub use diagnostics::{
    strip_ansi, DiagnosticItem, DiagnosticSeverity, DiagnosticsStore, DiagnosticsSummary,
    ParsedDiagnostic,
};
pub use error::{ErrorPayload, KernelError, KernelResult};
pub use events::{EventBus, KernelEvent, OutputStream, TaskRunRecord, TaskStatus};
pub use exec::{ExecOutput, ExecRequest, ExecutionEngine, PipelineOutput};
pub use fs::{FileEntry, ProjectOverviewSummary, ProjectWatcherManager};
pub use hardware::{
    FlashLeaseRequest, FlashLeaseResult, HardwareManager, HardwareToolchainInfo, SerialLogChunk,
    SerialOpenConfig, SerialPortInfo, WaveformSample,
};
pub use ipc::{
    default_ipc_endpoint, dispatch_agent_method, enforce_json_byte_budget,
    generate_mcp_client_config, list_mcp_tool_summaries, truncate_utf8_bytes, IpcClient,
    IpcHostStatus, IpcServer, McpClientConfig, McpToolSummary, BUDGET_DIAGNOSTICS_ERRORS,
    BUDGET_DOC_CONVERT, BUDGET_DOC_DIFF, BUDGET_FILE_PREVIEW, BUDGET_GIT_CONTEXT,
    BUDGET_HARDWARE_SERIAL, BUDGET_SERVICE_MANAGE, BUDGET_TERMINAL_SNAPSHOT,
    BUDGET_WORKSPACE_OVERVIEW,
};
pub use module::{
    ActionArtifact, ActionInputDef, ActionResult, ActionTable, FileFilter, LoadedModule,
    ModuleCategory, ModuleManifest, ModuleRegistry, ModuleRuntime, ModuleScope, ModuleSource,
    OfficialCatalogEntry,
};
pub use preview::{
    ArchiveEntry, DiffLineItem, DiffResponse, ElfSection, ElfSymbol, HeadingItem, HexLine,
    InlineDiffSegment, IocPin, PresentationSlide, PreviewHttpBridge, PreviewOptions,
    PreviewPayload, PreviewResponse, SpreadsheetSheet, SqliteTableInfo, StructuredDiffItem,
};
pub use project::{CloneProjectRequest, CreateProjectRequest, ProjectTemplate};
pub use pty::{PtyCreateRequest, PtyManager, PtySessionInfo, PtySnapshot, ShellInfo};
pub use service::{
    HealthProbe, HealthStatus, PortOwnerInfo, ServiceDefinition, ServiceInfo, ServiceLogEntry,
    ServiceManager, ServiceStatus,
};
pub use storage::{ProjectRecord, Storage};

pub const GLOBAL_PROJECT_ID: &str = "__global__";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExecutionScope {
    Project {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Global {
        #[serde(default)]
        cwd: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KernelPaths {
    pub home_dir: PathBuf,
    pub db_path: PathBuf,
    pub user_modules_dir: PathBuf,
    pub builtin_modules_dir: PathBuf,
}

impl KernelPaths {
    pub fn default_for_os(builtin_modules_dir: PathBuf) -> KernelResult<Self> {
        let home_dir = platform::default_home_dir()?;
        Ok(Self::from_dirs(home_dir, builtin_modules_dir))
    }

    /// Backwards-compatible alias delegating to [`Self::default_for_os`].
    pub fn default_macos(builtin_modules_dir: PathBuf) -> KernelResult<Self> {
        Self::default_for_os(builtin_modules_dir)
    }

    pub fn from_dirs(home_dir: PathBuf, builtin_modules_dir: PathBuf) -> Self {
        Self {
            db_path: home_dir.join("kova.db"),
            user_modules_dir: home_dir.join("modules"),
            home_dir,
            builtin_modules_dir,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContext {
    pub project: ProjectRecord,
    pub overview: ProjectOverviewSummary,
    pub modules: Vec<LoadedModule>,
}

/// The Kova Kernel: a standalone, execution-first engine that owns project lifecycle,
/// command execution, filesystem services, lightweight storage, event streaming,
/// and the declarative + QuickJS module runtime.
pub struct KovaKernel {
    paths: KernelPaths,
    storage: Arc<Storage>,
    events: EventBus,
    diagnostics: Arc<DiagnosticsStore>,
    executor: Arc<ExecutionEngine>,
    watcher: ProjectWatcherManager,
    modules: ModuleRegistry,
    runtime: ModuleRuntime,
    preview_bridge: Arc<PreviewHttpBridge>,
    pty: Arc<PtyManager>,
    services: Arc<ServiceManager>,
    hardware: Arc<HardwareManager>,
    active_project_id: std::sync::Mutex<Option<String>>,
}

impl KovaKernel {
    pub fn open(paths: KernelPaths) -> KernelResult<Self> {
        std::fs::create_dir_all(&paths.home_dir)?;
        std::fs::create_dir_all(&paths.user_modules_dir)?;

        let storage = Arc::new(Storage::open(&paths.db_path)?);
        let events = EventBus::default();
        let diagnostics = Arc::new(DiagnosticsStore::new(events.clone()));
        let executor = Arc::new(ExecutionEngine::with_diagnostics(
            events.clone(),
            Arc::clone(&storage),
            Arc::clone(&diagnostics),
        ));
        let watcher = ProjectWatcherManager::new(events.clone());
        let modules = ModuleRegistry::new(
            paths.builtin_modules_dir.clone(),
            paths.user_modules_dir.clone(),
            Arc::clone(&storage),
            events.clone(),
        )?;
        let hardware = Arc::new(HardwareManager::new(events.clone(), Arc::clone(&executor)));
        let runtime = ModuleRuntime::with_hardware(
            Arc::clone(&executor),
            Arc::clone(&storage),
            Arc::clone(&hardware),
        );
        let preview_bridge = Arc::new(PreviewHttpBridge::lazy(
            paths.home_dir.join("preview-cache"),
        )?);
        let pty = Arc::new(PtyManager::new(events.clone(), Arc::clone(&diagnostics)));
        let services = Arc::new(ServiceManager::new(events.clone(), Arc::clone(&diagnostics)));

        Ok(Self {
            paths,
            storage,
            events,
            diagnostics,
            executor,
            watcher,
            modules,
            runtime,
            preview_bridge,
            pty,
            services,
            hardware,
            active_project_id: std::sync::Mutex::new(None),
        })
    }

    pub fn active_project_id(&self) -> Option<String> {
        self.active_project_id
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }

    pub fn set_active_project_id(&self, project_id: Option<String>) {
        if let Ok(mut g) = self.active_project_id.lock() {
            *g = project_id;
        }
    }

    /// Gracefully stops file watchers, preview HTTP bridge, all managed project services,
    /// all PTY sessions, and closes all open OS serial port handles. Invoked on desktop exit.
    pub fn shutdown(&self) {
        self.watcher.stop();
        self.preview_bridge.stop();
        self.services.shutdown();
        self.pty.shutdown();
        self.hardware.shutdown();
    }

    pub fn diagnostics(&self) -> &Arc<DiagnosticsStore> {
        &self.diagnostics
    }

    pub fn pty(&self) -> &Arc<PtyManager> {
        &self.pty
    }

    pub fn services(&self) -> &Arc<ServiceManager> {
        &self.services
    }

    pub fn hardware(&self) -> &Arc<HardwareManager> {
        &self.hardware
    }

    pub fn preview_bridge(&self) -> &Arc<PreviewHttpBridge> {
        &self.preview_bridge
    }

    pub fn paths(&self) -> &KernelPaths {
        &self.paths
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn executor(&self) -> &Arc<ExecutionEngine> {
        &self.executor
    }

    pub fn get_setting(&self, key: &str) -> KernelResult<Option<Value>> {
        self.storage.get_setting(key)
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> KernelResult<()> {
        self.storage.set_setting(key, value)
    }

    pub fn list_templates(&self) -> Vec<ProjectTemplate> {
        project::list_templates()
    }

    pub fn list_recent_projects(&self) -> KernelResult<Vec<ProjectRecord>> {
        self.storage.list_projects()
    }

    pub fn remove_recent_project(&self, project_id: &str) -> KernelResult<bool> {
        self.storage.remove_project(project_id)
    }

    pub fn create_project(&self, req: CreateProjectRequest) -> KernelResult<WorkspaceContext> {
        let project = project::create_project(&self.storage, &self.executor, req)?;
        self.build_workspace_context(project)
    }

    pub fn open_project(&self, path: &str) -> KernelResult<WorkspaceContext> {
        let project = project::open_project(&self.storage, path)?;
        self.build_workspace_context(project)
    }

    pub fn open_project_by_id(&self, project_id: &str) -> KernelResult<WorkspaceContext> {
        let project = self
            .storage
            .get_project(project_id)?
            .ok_or_else(|| KernelError::NotFound(format!("project not found: {project_id}")))?;
        self.open_project(&project.root_path)
    }

    pub fn clone_project(&self, req: CloneProjectRequest) -> KernelResult<WorkspaceContext> {
        let project = project::clone_project(&self.storage, &self.executor, req)?;
        self.build_workspace_context(project)
    }

    pub fn get_workspace_context(&self, project_id: &str) -> KernelResult<WorkspaceContext> {
        let project = self
            .storage
            .get_project(project_id)?
            .ok_or_else(|| KernelError::NotFound(format!("project not found: {project_id}")))?;
        self.build_workspace_context(project)
    }

    pub fn list_project_dir(
        &self,
        project_id: &str,
        rel_path: &str,
        include_hidden: bool,
    ) -> KernelResult<Vec<FileEntry>> {
        let project = self.require_project(project_id)?;
        fs::list_dir(Path::new(&project.root_path), rel_path, include_hidden)
    }

    pub fn list_modules(&self, project_id: Option<&str>) -> KernelResult<Vec<LoadedModule>> {
        if let Some(pid) = project_id {
            let project = self.require_project(pid)?;
            Ok(self
                .modules
                .list_for_project(&project.id, Path::new(&project.root_path)))
        } else {
            Ok(self.modules.list_all())
        }
    }

    pub fn set_project_module_override(
        &self,
        project_id: &str,
        module_id: &str,
        enabled: Option<bool>,
    ) -> KernelResult<WorkspaceContext> {
        let project = self.require_project(project_id)?;
        self.modules
            .set_project_module_override(&project.id, module_id, enabled)?;
        self.build_workspace_context(project)
    }

    pub fn list_toolbox_modules(&self) -> Vec<LoadedModule> {
        self.modules.list_for_toolbox()
    }

    pub fn reload_modules(&self) -> KernelResult<Vec<LoadedModule>> {
        self.modules.reload()
    }

    pub fn set_module_enabled(&self, module_id: &str, enabled: bool) -> KernelResult<Vec<LoadedModule>> {
        self.modules.set_module_enabled(module_id, enabled)
    }

    pub fn delete_module(&self, module_id: &str) -> KernelResult<Vec<LoadedModule>> {
        self.modules.delete_module(module_id)
    }

    pub fn list_official_catalog(&self) -> Vec<OfficialCatalogEntry> {
        self.modules.list_official_catalog()
    }

    pub fn install_official_module(&self, module_id: &str) -> KernelResult<Vec<LoadedModule>> {
        self.modules.install_official_module(module_id)
    }

    pub fn add_module_dir(&self, dir_path: &str) -> KernelResult<Vec<LoadedModule>> {
        self.modules.add_module_dir(dir_path)
    }

    pub fn remove_module_dir(&self, dir_path: &str) -> KernelResult<Vec<LoadedModule>> {
        self.modules.remove_module_dir(dir_path)
    }

    pub fn extra_module_dirs(&self) -> Vec<String> {
        self.modules
            .extra_module_dirs()
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    pub fn create_sample_module(&self) -> KernelResult<String> {
        let dir = self.modules.create_sample_module()?;
        Ok(dir.to_string_lossy().into_owned())
    }

    pub fn query_module(
        &self,
        project_id: &str,
        module_id: &str,
        query_name: &str,
        params: Value,
    ) -> KernelResult<Value> {
        self.query_module_scoped(
            ExecutionScope::Project {
                project_id: project_id.to_string(),
            },
            module_id,
            query_name,
            params,
        )
    }

    pub fn query_module_scoped(
        &self,
        scope: ExecutionScope,
        module_id: &str,
        query_name: &str,
        params: Value,
    ) -> KernelResult<Value> {
        let (project, is_global) = self.resolve_scope(&scope)?;
        let module = self.require_runnable_module(module_id, is_global)?;
        self.runtime.query(&module, &project, query_name, params)
    }

    pub fn invoke_module_action(
        &self,
        project_id: &str,
        module_id: &str,
        action_id: &str,
        inputs: Value,
    ) -> KernelResult<ActionResult> {
        self.invoke_module_action_scoped(
            ExecutionScope::Project {
                project_id: project_id.to_string(),
            },
            module_id,
            action_id,
            inputs,
        )
    }

    pub fn invoke_module_action_scoped(
        &self,
        scope: ExecutionScope,
        module_id: &str,
        action_id: &str,
        inputs: Value,
    ) -> KernelResult<ActionResult> {
        let (project, is_global) = self.resolve_scope(&scope)?;
        let module = self.require_runnable_module(module_id, is_global)?;
        self.runtime
            .invoke_action(&module, &project, action_id, inputs)
    }

    pub fn exec(&self, req: ExecRequest) -> KernelResult<ExecOutput> {
        self.executor.run(req)
    }

    pub fn list_task_runs(
        &self,
        project_id: Option<&str>,
        limit: usize,
    ) -> KernelResult<Vec<TaskRunRecord>> {
        let mut runs = self.storage.list_task_runs(project_id, limit)?;
        let active = self.executor.active_runs();
        for run in active {
            if let Some(pid) = project_id {
                if run.project_id.as_deref().is_some_and(|p| p != pid) {
                    continue;
                }
            }
            if !runs.iter().any(|r| r.run_id == run.run_id) {
                runs.insert(0, run);
            }
        }
        Ok(runs)
    }

    pub fn cancel_task(&self, run_id: &str) -> KernelResult<bool> {
        self.executor.cancel(run_id)
    }

    pub fn stop_watcher(&self) {
        self.watcher.stop();
    }

    // ---- M2: Universal Read-Only Preview, Diff & Conversion APIs ----

    pub fn preview_file(
        &self,
        scope: ExecutionScope,
        file_path: &str,
        options: PreviewOptions,
    ) -> KernelResult<PreviewResponse> {
        let trimmed = file_path.trim();
        if trimmed.is_empty() {
            return Err(KernelError::InvalidInput("文件路径不能为空".into()));
        }
        match scope {
            ExecutionScope::Project { project_id } => {
                let project = self.require_project(&project_id)?;
                let root = PathBuf::from(&project.root_path);
                let _ = self
                    .preview_bridge
                    .register_root(&project.id, root.clone());
                let resolved = fs::resolve_project_path(&root, trimmed)?;
                preview::preview_path(
                    &resolved,
                    Some((project.id.as_str(), root.as_path())),
                    &self.preview_bridge,
                    &options,
                )
            }
            ExecutionScope::Global { cwd } => {
                let p = Path::new(trimmed);
                let resolved = if p.is_absolute() {
                    p.to_path_buf()
                } else if let Some(base) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    PathBuf::from(base).join(p)
                } else {
                    platform::user_home_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(p)
                };
                preview::preview_path(&resolved, None, &self.preview_bridge, &options)
            }
        }
    }

    pub fn diff_files(&self, left_path: &str, right_path: &str) -> KernelResult<DiffResponse> {
        preview::diff_files(Path::new(left_path.trim()), Path::new(right_path.trim()))
    }

    pub fn diff_git_file(
        &self,
        project_id: &str,
        rel_path: &str,
        base_rev: &str,
        target_rev: &str,
    ) -> KernelResult<DiffResponse> {
        let project = self.require_project(project_id)?;
        preview::diff_git_file(Path::new(&project.root_path), rel_path, base_rev, target_rev)
    }

    pub fn detect_convert_toolchains(&self) -> Vec<ToolchainInfo> {
        convert::detect_convert_toolchains()
    }

    pub fn convert_document(&self, req: ConvertRequest) -> KernelResult<ConvertResponse> {
        convert::convert_document(&req)
    }

    pub fn transpile_structured(&self, req: TranspileRequest) -> KernelResult<TranspileResponse> {
        convert::transpile_structured(&req)
    }

    // ---- M3: Modern Cross-Platform PTY Terminal APIs ----

    pub fn list_available_shells(&self) -> Vec<ShellInfo> {
        self.pty.list_shells()
    }

    pub fn pty_create(&self, req: PtyCreateRequest) -> KernelResult<PtySessionInfo> {
        self.pty.create(req)
    }

    pub fn pty_write(&self, session_id: &str, data: &str) -> KernelResult<()> {
        self.pty.write(session_id, data)
    }

    pub fn pty_resize(&self, session_id: &str, cols: u16, rows: u16) -> KernelResult<()> {
        self.pty.resize(session_id, cols, rows)
    }

    pub fn pty_close(&self, session_id: &str) -> KernelResult<bool> {
        self.pty.close(session_id)
    }

    pub fn pty_list(&self) -> Vec<PtySessionInfo> {
        self.pty.list()
    }

    pub fn pty_snapshot(&self, session_id: &str) -> KernelResult<PtySnapshot> {
        self.pty.snapshot(session_id)
    }

    pub fn pty_read_clean_tail(&self, session_id: &str, tail_lines: usize) -> KernelResult<String> {
        self.pty.read_clean_tail(session_id, tail_lines)
    }

    // ---- M3: Project Services, Health Probes & Port Guard APIs ----

    pub fn service_discover(&self, project_id: &str) -> KernelResult<Vec<ServiceDefinition>> {
        let project = self.require_project(project_id)?;
        Ok(self.services.discover(Path::new(&project.root_path)))
    }

    pub fn service_list(&self, project_id: &str) -> KernelResult<Vec<ServiceInfo>> {
        let project = self.require_project(project_id)?;
        Ok(self.services.list(&project.id, Path::new(&project.root_path)))
    }

    pub fn service_start(&self, project_id: &str, service_id: &str) -> KernelResult<ServiceInfo> {
        let project = self.require_project(project_id)?;
        self.services
            .start(&project.id, Path::new(&project.root_path), service_id)
    }

    pub fn service_stop(&self, project_id: &str, service_id: &str) -> KernelResult<ServiceInfo> {
        let project = self.require_project(project_id)?;
        self.services.stop(&project.id, service_id)
    }

    pub fn service_restart(&self, project_id: &str, service_id: &str) -> KernelResult<ServiceInfo> {
        let project = self.require_project(project_id)?;
        self.services
            .restart(&project.id, Path::new(&project.root_path), service_id)
    }

    pub fn service_start_all(&self, project_id: &str) -> KernelResult<Vec<ServiceInfo>> {
        let project = self.require_project(project_id)?;
        self.services
            .start_all(&project.id, Path::new(&project.root_path))
    }

    pub fn service_stop_all(&self, project_id: &str) -> KernelResult<Vec<ServiceInfo>> {
        let project = self.require_project(project_id)?;
        self.services.stop_all(&project.id)
    }

    pub fn service_logs(
        &self,
        project_id: &str,
        service_id: &str,
        tail_lines: usize,
    ) -> KernelResult<Vec<ServiceLogEntry>> {
        let project = self.require_project(project_id)?;
        self.services.logs(&project.id, service_id, tail_lines)
    }

    pub fn inspect_port(&self, port: u16) -> KernelResult<Vec<PortOwnerInfo>> {
        service::inspect_port(port)
    }

    pub fn kill_port_owner(&self, pid: u32) -> KernelResult<bool> {
        service::kill_port_owner(pid)
    }

    // ---- M3: Real-Time Diagnostics & Error Extraction APIs ----

    pub fn list_diagnostics(
        &self,
        project_id: Option<&str>,
        source: Option<&str>,
        severity: Option<DiagnosticSeverity>,
        limit: usize,
    ) -> Vec<DiagnosticItem> {
        self.diagnostics.list(project_id, source, severity, limit)
    }

    pub fn diagnostics_summary(&self, project_id: Option<&str>) -> DiagnosticsSummary {
        self.diagnostics.summary(project_id)
    }

    pub fn clear_diagnostics(&self, project_id: Option<&str>) {
        self.diagnostics.clear(project_id);
    }

    // ---- M3: OS-Aware Hardware Development & Native Serial APIs ----

    pub fn list_serial_ports(&self) -> Vec<SerialPortInfo> {
        self.hardware.list_serial_ports()
    }

    pub fn detect_hardware_toolchains(&self) -> Vec<HardwareToolchainInfo> {
        self.hardware.detect_hardware_toolchains()
    }

    pub fn serial_open(&self, config: SerialOpenConfig) -> KernelResult<SerialOpenConfig> {
        self.hardware.serial_open(config)
    }

    pub fn serial_close(&self, port_name: &str) -> KernelResult<bool> {
        self.hardware.serial_close(port_name)
    }

    pub fn serial_write(
        &self,
        port_name: &str,
        data: &str,
        hex_mode: bool,
    ) -> KernelResult<usize> {
        self.hardware.serial_write(port_name, data, hex_mode)
    }

    pub fn serial_read_tail(
        &self,
        port_name: &str,
        max_chunks: usize,
    ) -> KernelResult<Vec<SerialLogChunk>> {
        self.hardware.serial_read_tail(port_name, max_chunks)
    }

    pub fn serial_read_text_tail(
        &self,
        port_name: &str,
        max_lines: usize,
    ) -> KernelResult<String> {
        self.hardware.serial_read_text_tail(port_name, max_lines)
    }

    pub fn serial_list_open(&self) -> Vec<SerialOpenConfig> {
        self.hardware.serial_list_open()
    }

    pub fn flash_with_lease(&self, req: FlashLeaseRequest) -> KernelResult<FlashLeaseResult> {
        self.hardware.flash_with_lease(req)
    }

    fn resolve_scope(&self, scope: &ExecutionScope) -> KernelResult<(ProjectRecord, bool)> {
        match scope {
            ExecutionScope::Project { project_id } => Ok((self.require_project(project_id)?, false)),
            ExecutionScope::Global { cwd } => {
                let root = match cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(dir) => {
                        let p = PathBuf::from(dir);
                        if !p.is_dir() {
                            return Err(KernelError::InvalidInput(format!(
                                "工作目录不存在：{dir}"
                            )));
                        }
                        p
                    }
                    None => platform::user_home_dir()
                        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))),
                };

                Ok((
                    ProjectRecord {
                        id: GLOBAL_PROJECT_ID.to_string(),
                        name: "工具箱".to_string(),
                        root_path: root.to_string_lossy().into_owned(),
                        created_at: String::new(),
                        last_opened_at: String::new(),
                        pinned: false,
                    },
                    true,
                ))
            }
        }
    }

    fn require_runnable_module(
        &self,
        module_id: &str,
        is_global: bool,
    ) -> KernelResult<LoadedModule> {
        let module = self
            .modules
            .get(module_id)
            .ok_or_else(|| KernelError::NotFound(format!("module not found: {module_id}")))?;
        if !module.compatible {
            return Err(KernelError::Module(
                module
                    .incompatibility_reason
                    .clone()
                    .unwrap_or_else(|| format!("模块 '{}' 不支持当前操作系统", module.manifest.id)),
            ));
        }
        if is_global && module.manifest.scope == ModuleScope::Project {
            return Err(KernelError::InvalidInput(format!(
                "模块 '{}' 仅支持在项目模式下运行",
                module.manifest.name
            )));
        }
        Ok(module)
    }

    fn require_project(&self, project_id: &str) -> KernelResult<ProjectRecord> {
        self.storage
            .get_project(project_id)?
            .ok_or_else(|| KernelError::NotFound(format!("project not found: {project_id}")))
    }

    fn build_workspace_context(&self, project: ProjectRecord) -> KernelResult<WorkspaceContext> {
        let root = PathBuf::from(&project.root_path);
        let overview = fs::summarize_project(&root)?;
        let modules = self.modules.list_for_project(&project.id, &root);
        let _ = self
            .preview_bridge
            .register_root(&project.id, root.clone());
        self.watcher.watch_project(project.id.clone(), root);
        self.set_active_project_id(Some(project.id.clone()));
        Ok(WorkspaceContext {
            project,
            overview,
            modules,
        })
    }
}
