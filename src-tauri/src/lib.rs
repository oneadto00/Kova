use kova_kernel::{
    default_ipc_endpoint, generate_mcp_client_config, list_mcp_tool_summaries, ActionResult,
    CloneProjectRequest, ConvertRequest, ConvertResponse, CreateProjectRequest, DiagnosticItem,
    DiagnosticSeverity, DiagnosticsSummary, DiffResponse, ExecRequest, ExecutionScope, FileEntry,
    FlashLeaseRequest, FlashLeaseResult, HardwareToolchainInfo, IpcHostStatus, IpcServer,
    KernelPaths, KovaKernel, LoadedModule, McpClientConfig, McpToolSummary, OfficialCatalogEntry,
    PortOwnerInfo, PreviewOptions, PreviewResponse, ProjectRecord, ProjectTemplate,
    PtyCreateRequest, PtySessionInfo, PtySnapshot, SerialLogChunk, SerialOpenConfig,
    SerialPortInfo, ServiceDefinition, ServiceInfo, ServiceLogEntry, ShellInfo, TaskRunRecord,
    ToolchainInfo, TranspileRequest, TranspileResponse, WorkspaceContext,
};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

struct AppState {
    kernel: Arc<KovaKernel>,
    ipc_server: Mutex<Option<IpcServer>>,
    ipc_error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct McpStatusResponse {
    host: IpcHostStatus,
    host_error: Option<String>,
    binary_path: String,
    binary_found: bool,
    tools: Vec<McpToolSummary>,
    supported_clients: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KernelInfo {
    version: String,
    os: String,
    arch: String,
    home_dir: String,
    user_modules_dir: String,
    builtin_modules_dir: String,
    extra_module_dirs: Vec<String>,
    default_projects_dir: String,
}

fn map_err<E: Into<String>>(err: E) -> String {
    err.into()
}

#[tauri::command]
fn get_kernel_info(state: State<'_, AppState>) -> KernelInfo {
    let paths = state.kernel.paths();
    let default_projects_dir = kova_kernel::platform::user_home_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .to_string_lossy()
        .into_owned();
    KernelInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: kova_kernel::platform::current_os().to_string(),
        arch: kova_kernel::platform::current_arch().to_string(),
        home_dir: paths.home_dir.to_string_lossy().into_owned(),
        user_modules_dir: paths.user_modules_dir.to_string_lossy().into_owned(),
        builtin_modules_dir: paths.builtin_modules_dir.to_string_lossy().into_owned(),
        extra_module_dirs: state.kernel.extra_module_dirs(),
        default_projects_dir,
    }
}

#[tauri::command]
fn get_setting(state: State<'_, AppState>, key: String) -> Result<Option<Value>, String> {
    state.kernel.get_setting(&key).map_err(map_err)
}

#[tauri::command]
fn set_setting(state: State<'_, AppState>, key: String, value: Value) -> Result<(), String> {
    state.kernel.set_setting(&key, &value).map_err(map_err)
}

#[tauri::command]
fn list_templates(state: State<'_, AppState>) -> Vec<ProjectTemplate> {
    state.kernel.list_templates()
}

#[tauri::command]
fn list_recent_projects(state: State<'_, AppState>) -> Result<Vec<ProjectRecord>, String> {
    state.kernel.list_recent_projects().map_err(map_err)
}

#[tauri::command]
fn remove_recent_project(state: State<'_, AppState>, project_id: String) -> Result<bool, String> {
    state
        .kernel
        .remove_recent_project(&project_id)
        .map_err(map_err)
}

#[tauri::command]
async fn create_project(
    state: State<'_, AppState>,
    request: CreateProjectRequest,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.create_project(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn open_project(
    state: State<'_, AppState>,
    path: String,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.open_project(&path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn open_project_by_id(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.open_project_by_id(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn clone_project(
    state: State<'_, AppState>,
    request: CloneProjectRequest,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.clone_project(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn refresh_workspace(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.get_workspace_context(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
fn list_project_dir(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    include_hidden: Option<bool>,
) -> Result<Vec<FileEntry>, String> {
    state
        .kernel
        .list_project_dir(&project_id, &rel_path, include_hidden.unwrap_or(false))
        .map_err(map_err)
}

#[tauri::command]
fn list_modules(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<LoadedModule>, String> {
    state
        .kernel
        .list_modules(project_id.as_deref())
        .map_err(map_err)
}

#[tauri::command]
fn list_toolbox_modules(state: State<'_, AppState>) -> Vec<LoadedModule> {
    state.kernel.list_toolbox_modules()
}

#[tauri::command]
fn reload_modules(state: State<'_, AppState>) -> Result<Vec<LoadedModule>, String> {
    state.kernel.reload_modules().map_err(map_err)
}

#[tauri::command]
fn set_module_enabled(
    state: State<'_, AppState>,
    module_id: String,
    enabled: bool,
) -> Result<Vec<LoadedModule>, String> {
    state
        .kernel
        .set_module_enabled(&module_id, enabled)
        .map_err(map_err)
}

#[tauri::command]
async fn set_project_module_override(
    state: State<'_, AppState>,
    project_id: String,
    module_id: String,
    enabled: Option<bool>,
) -> Result<WorkspaceContext, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.set_project_module_override(&project_id, &module_id, enabled)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
fn delete_module(state: State<'_, AppState>, module_id: String) -> Result<Vec<LoadedModule>, String> {
    state.kernel.delete_module(&module_id).map_err(map_err)
}

#[tauri::command]
fn list_official_catalog(state: State<'_, AppState>) -> Vec<OfficialCatalogEntry> {
    state.kernel.list_official_catalog()
}

#[tauri::command]
fn install_official_module(
    state: State<'_, AppState>,
    module_id: String,
) -> Result<Vec<LoadedModule>, String> {
    state
        .kernel
        .install_official_module(&module_id)
        .map_err(map_err)
}

#[tauri::command]
fn add_module_dir(state: State<'_, AppState>, dir_path: String) -> Result<Vec<LoadedModule>, String> {
    state.kernel.add_module_dir(&dir_path).map_err(map_err)
}

#[tauri::command]
fn remove_module_dir(
    state: State<'_, AppState>,
    dir_path: String,
) -> Result<Vec<LoadedModule>, String> {
    state.kernel.remove_module_dir(&dir_path).map_err(map_err)
}

#[tauri::command]
fn create_sample_module(state: State<'_, AppState>) -> Result<String, String> {
    state.kernel.create_sample_module().map_err(map_err)
}

#[tauri::command]
async fn query_module(
    state: State<'_, AppState>,
    project_id: String,
    module_id: String,
    query_name: String,
    params: Option<Value>,
) -> Result<Value, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.query_module(
            &project_id,
            &module_id,
            &query_name,
            params.unwrap_or_else(|| serde_json::json!({})),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn query_module_scoped(
    state: State<'_, AppState>,
    scope: ExecutionScope,
    module_id: String,
    query_name: String,
    params: Option<Value>,
) -> Result<Value, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.query_module_scoped(
            scope,
            &module_id,
            &query_name,
            params.unwrap_or_else(|| serde_json::json!({})),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn invoke_module_action(
    state: State<'_, AppState>,
    project_id: String,
    module_id: String,
    action_id: String,
    inputs: Option<Value>,
) -> Result<ActionResult, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.invoke_module_action(
            &project_id,
            &module_id,
            &action_id,
            inputs.unwrap_or_else(|| serde_json::json!({})),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn invoke_module_action_scoped(
    state: State<'_, AppState>,
    scope: ExecutionScope,
    module_id: String,
    action_id: String,
    inputs: Option<Value>,
) -> Result<ActionResult, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.invoke_module_action_scoped(
            scope,
            &module_id,
            &action_id,
            inputs.unwrap_or_else(|| serde_json::json!({})),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn run_command(
    state: State<'_, AppState>,
    request: ExecRequest,
) -> Result<kova_kernel::ExecOutput, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.exec(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
fn list_task_runs(
    state: State<'_, AppState>,
    project_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<TaskRunRecord>, String> {
    state
        .kernel
        .list_task_runs(project_id.as_deref(), limit.unwrap_or(60))
        .map_err(map_err)
}

#[tauri::command]
fn cancel_task(state: State<'_, AppState>, run_id: String) -> Result<bool, String> {
    state.kernel.cancel_task(&run_id).map_err(map_err)
}

#[tauri::command]
fn open_in_file_manager(path: String) -> Result<(), String> {
    kova_kernel::platform::open_in_file_manager(Path::new(&path)).map_err(map_err)
}

#[tauri::command]
fn open_in_external_app(path: String, line: Option<u32>) -> Result<(), String> {
    kova_kernel::platform::open_in_external_app(Path::new(&path), line).map_err(map_err)
}

#[tauri::command]
fn open_in_external_terminal(path: String) -> Result<(), String> {
    kova_kernel::platform::open_in_external_terminal(Path::new(&path)).map_err(map_err)
}

/// Backwards-compatible alias delegating to cross-platform `open_in_file_manager`.
#[tauri::command]
fn open_in_finder(path: String) -> Result<(), String> {
    kova_kernel::platform::open_in_file_manager(Path::new(&path)).map_err(map_err)
}

/// Backwards-compatible alias delegating to cross-platform `open_in_external_terminal`.
#[tauri::command]
fn open_in_terminal(path: String) -> Result<(), String> {
    kova_kernel::platform::open_in_external_terminal(Path::new(&path)).map_err(map_err)
}

// ---- M2 Commands ----

#[tauri::command]
async fn preview_file(
    state: State<'_, AppState>,
    scope: ExecutionScope,
    file_path: String,
    options: Option<PreviewOptions>,
) -> Result<PreviewResponse, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.preview_file(scope, &file_path, options.unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn diff_files(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
) -> Result<DiffResponse, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.diff_files(&left_path, &right_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn diff_git_file(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    base_rev: String,
    target_rev: String,
) -> Result<DiffResponse, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || {
        kernel.diff_git_file(&project_id, &rel_path, &base_rev, &target_rev)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(map_err)
}

#[tauri::command]
async fn detect_convert_toolchains(state: State<'_, AppState>) -> Result<Vec<ToolchainInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.detect_convert_toolchains())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn convert_document(
    state: State<'_, AppState>,
    request: ConvertRequest,
) -> Result<ConvertResponse, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.convert_document(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn transpile_structured(
    state: State<'_, AppState>,
    request: TranspileRequest,
) -> Result<TranspileResponse, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.transpile_structured(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

// ---- M3 Commands: PTY Terminal ----

#[tauri::command]
fn list_available_shells(state: State<'_, AppState>) -> Vec<ShellInfo> {
    state.kernel.list_available_shells()
}

#[tauri::command]
async fn pty_create(
    state: State<'_, AppState>,
    request: PtyCreateRequest,
) -> Result<PtySessionInfo, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.pty_create(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
fn pty_write(state: State<'_, AppState>, session_id: String, data: String) -> Result<(), String> {
    state.kernel.pty_write(&session_id, &data).map_err(map_err)
}

#[tauri::command]
fn pty_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state
        .kernel
        .pty_resize(&session_id, cols, rows)
        .map_err(map_err)
}

#[tauri::command]
fn pty_close(state: State<'_, AppState>, session_id: String) -> Result<bool, String> {
    state.kernel.pty_close(&session_id).map_err(map_err)
}

#[tauri::command]
fn pty_list(state: State<'_, AppState>) -> Vec<PtySessionInfo> {
    state.kernel.pty_list()
}

#[tauri::command]
fn pty_snapshot(state: State<'_, AppState>, session_id: String) -> Result<PtySnapshot, String> {
    state.kernel.pty_snapshot(&session_id).map_err(map_err)
}

#[tauri::command]
fn pty_read_clean_tail(
    state: State<'_, AppState>,
    session_id: String,
    tail_lines: Option<usize>,
) -> Result<String, String> {
    state
        .kernel
        .pty_read_clean_tail(&session_id, tail_lines.unwrap_or(200))
        .map_err(map_err)
}

// ---- M3 Commands: Project Services & Port Guard ----

#[tauri::command]
async fn service_discover(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ServiceDefinition>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_discover(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_list(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ServiceInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_list(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_start(
    state: State<'_, AppState>,
    project_id: String,
    service_id: String,
) -> Result<ServiceInfo, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_start(&project_id, &service_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_stop(
    state: State<'_, AppState>,
    project_id: String,
    service_id: String,
) -> Result<ServiceInfo, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_stop(&project_id, &service_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_restart(
    state: State<'_, AppState>,
    project_id: String,
    service_id: String,
) -> Result<ServiceInfo, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_restart(&project_id, &service_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_start_all(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ServiceInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_start_all(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn service_stop_all(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ServiceInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.service_stop_all(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
fn service_logs(
    state: State<'_, AppState>,
    project_id: String,
    service_id: String,
    tail_lines: Option<usize>,
) -> Result<Vec<ServiceLogEntry>, String> {
    state
        .kernel
        .service_logs(&project_id, &service_id, tail_lines.unwrap_or(400))
        .map_err(map_err)
}

#[tauri::command]
async fn inspect_port(
    state: State<'_, AppState>,
    port: u16,
) -> Result<Vec<PortOwnerInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.inspect_port(port))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn kill_port_owner(state: State<'_, AppState>, pid: u32) -> Result<bool, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.kill_port_owner(pid))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

// ---- M3 Commands: Diagnostics ----

#[tauri::command]
fn list_diagnostics(
    state: State<'_, AppState>,
    project_id: Option<String>,
    source: Option<String>,
    severity: Option<DiagnosticSeverity>,
    limit: Option<usize>,
) -> Vec<DiagnosticItem> {
    state.kernel.list_diagnostics(
        project_id.as_deref(),
        source.as_deref(),
        severity,
        limit.unwrap_or(200),
    )
}

#[tauri::command]
fn diagnostics_summary(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> DiagnosticsSummary {
    state.kernel.diagnostics_summary(project_id.as_deref())
}

#[tauri::command]
fn clear_diagnostics(state: State<'_, AppState>, project_id: Option<String>) {
    state.kernel.clear_diagnostics(project_id.as_deref());
}

// ---- M3 Commands: Hardware & Native Serial ----

#[tauri::command]
async fn list_serial_ports(state: State<'_, AppState>) -> Result<Vec<SerialPortInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.list_serial_ports())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn detect_hardware_toolchains(
    state: State<'_, AppState>,
) -> Result<Vec<HardwareToolchainInfo>, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.detect_hardware_toolchains())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn serial_open(
    state: State<'_, AppState>,
    config: SerialOpenConfig,
) -> Result<SerialOpenConfig, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.serial_open(config))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
async fn serial_close(state: State<'_, AppState>, port_name: String) -> Result<bool, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.serial_close(&port_name))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

#[tauri::command]
fn serial_write(
    state: State<'_, AppState>,
    port_name: String,
    data: String,
    hex_mode: Option<bool>,
) -> Result<usize, String> {
    state
        .kernel
        .serial_write(&port_name, &data, hex_mode.unwrap_or(false))
        .map_err(map_err)
}

#[tauri::command]
fn serial_read_tail(
    state: State<'_, AppState>,
    port_name: String,
    max_chunks: Option<usize>,
) -> Result<Vec<SerialLogChunk>, String> {
    state
        .kernel
        .serial_read_tail(&port_name, max_chunks.unwrap_or(400))
        .map_err(map_err)
}

#[tauri::command]
fn serial_list_open(state: State<'_, AppState>) -> Vec<SerialOpenConfig> {
    state.kernel.serial_list_open()
}

#[tauri::command]
async fn flash_with_lease(
    state: State<'_, AppState>,
    request: FlashLeaseRequest,
) -> Result<FlashLeaseResult, String> {
    let kernel = Arc::clone(&state.kernel);
    tauri::async_runtime::spawn_blocking(move || kernel.flash_with_lease(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(map_err)
}

// ---- M4 Commands: Shared Host IPC & MCP Integration ----

fn resolve_kova_mcp_binary_path(app: &AppHandle) -> (String, bool) {
    let bin_name = if cfg!(windows) {
        "kova-mcp.exe"
    } else {
        "kova-mcp"
    };

    // 1. Sibling of current desktop executable (packaged app Contents/MacOS/kova-mcp OR target/{debug,release}/kova-mcp)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                let canon = std::fs::canonicalize(&sibling).unwrap_or(sibling);
                return (canon.to_string_lossy().into_owned(), true);
            }
        }
    }

    // 2. Tauri resource_dir (bundled resources fallback)
    if let Ok(res_dir) = app.path().resource_dir() {
        for rel in [bin_name, &format!("bin/{bin_name}")] {
            let candidate = res_dir.join(rel);
            if candidate.is_file() {
                let canon = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                return (canon.to_string_lossy().into_owned(), true);
            }
        }
    }

    // 3. Dev workspace target/release & target/debug
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    for profile in ["release", "debug"] {
        let candidate = workspace_root.join("target").join(profile).join(bin_name);
        if candidate.is_file() {
            let canon = std::fs::canonicalize(&candidate).unwrap_or(candidate);
            return (canon.to_string_lossy().into_owned(), true);
        }
    }

    // 4. PATH lookup
    if let Some(in_path) = kova_kernel::platform::find_executable_in_path("kova-mcp") {
        let canon = std::fs::canonicalize(&in_path).unwrap_or(in_path);
        return (canon.to_string_lossy().into_owned(), true);
    }

    // Fallback expected location hint
    let expected = workspace_root.join("target").join("release").join(bin_name);
    (expected.to_string_lossy().into_owned(), false)
}

#[tauri::command]
fn get_mcp_status(app: AppHandle, state: State<'_, AppState>) -> McpStatusResponse {
    let (binary_path, binary_found) = resolve_kova_mcp_binary_path(&app);
    let endpoint = default_ipc_endpoint(&state.kernel.paths().home_dir);

    let host = state
        .ipc_server
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|srv| srv.status()))
        .unwrap_or_else(|| IpcHostStatus {
            online: false,
            endpoint,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            mode: "standalone".to_string(),
            total_requests: 0,
            active_clients: 0,
            last_request_at: None,
            last_method: None,
            started_at: String::new(),
        });

    McpStatusResponse {
        host,
        host_error: state.ipc_error.clone(),
        binary_path,
        binary_found,
        tools: list_mcp_tool_summaries(),
        supported_clients: vec![
            "claude".into(),
            "codex".into(),
            "antigravity".into(),
            "cursor".into(),
            "dsh".into(),
            "generic".into(),
        ],
    }
}

#[tauri::command]
fn get_mcp_client_config(app: AppHandle, client: String) -> Result<McpClientConfig, String> {
    let (binary_path, _) = resolve_kova_mcp_binary_path(&app);
    generate_mcp_client_config(&client, &binary_path).map_err(map_err)
}

fn locate_builtin_modules_dir(app: &AppHandle) -> PathBuf {
    if let Ok(res_dir) = app.path().resource_dir() {
        let bundled = res_dir.join("modules");
        if bundled.is_dir() {
            return bundled;
        }
    }
    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../modules");
    if dev_dir.is_dir() {
        return dev_dir;
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("modules")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let builtin_dir = locate_builtin_modules_dir(app.handle());
            let paths = KernelPaths::default_for_os(builtin_dir)
                .expect("failed resolving Kova home paths");
            let kernel = Arc::new(KovaKernel::open(paths).expect("failed initializing KovaKernel"));

            // Forward kernel events directly to the webview
            let mut rx = kernel.events().subscribe();
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = handle.emit("kova://event", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // M4: Start local shared-host IPC server (Unix Domain Socket / Windows Named Pipe)
            let (ipc_server, ipc_error) = match IpcServer::start(Arc::clone(&kernel)) {
                Ok(srv) => (Some(srv), None),
                Err(err) => {
                    eprintln!("[kova] local shared-host IPC failed to start: {err}");
                    (None, Some(err.to_string()))
                }
            };

            app.manage(AppState {
                kernel,
                ipc_server: Mutex::new(ipc_server),
                ipc_error,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_kernel_info,
            get_setting,
            set_setting,
            list_templates,
            list_recent_projects,
            remove_recent_project,
            create_project,
            open_project,
            open_project_by_id,
            clone_project,
            refresh_workspace,
            list_project_dir,
            list_modules,
            list_toolbox_modules,
            reload_modules,
            set_module_enabled,
            set_project_module_override,
            delete_module,
            list_official_catalog,
            install_official_module,
            add_module_dir,
            remove_module_dir,
            create_sample_module,
            query_module,
            query_module_scoped,
            invoke_module_action,
            invoke_module_action_scoped,
            run_command,
            list_task_runs,
            cancel_task,
            open_in_file_manager,
            open_in_external_app,
            open_in_external_terminal,
            open_in_finder,
            open_in_terminal,
            preview_file,
            diff_files,
            diff_git_file,
            detect_convert_toolchains,
            convert_document,
            transpile_structured,
            // M3: PTY Terminal
            list_available_shells,
            pty_create,
            pty_write,
            pty_resize,
            pty_close,
            pty_list,
            pty_snapshot,
            pty_read_clean_tail,
            // M3: Project Services & Port Guard
            service_discover,
            service_list,
            service_start,
            service_stop,
            service_restart,
            service_start_all,
            service_stop_all,
            service_logs,
            inspect_port,
            kill_port_owner,
            // M3: Diagnostics
            list_diagnostics,
            diagnostics_summary,
            clear_diagnostics,
            // M3: Hardware & Native Serial
            list_serial_ports,
            detect_hardware_toolchains,
            serial_open,
            serial_close,
            serial_write,
            serial_read_tail,
            serial_list_open,
            flash_with_lease,
            // M4: Shared Host IPC & MCP
            get_mcp_status,
            get_mcp_client_config,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Kova");

    app.run(|app_handle, event| {
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            if let Some(state) = app_handle.try_state::<AppState>() {
                if let Ok(mut guard) = state.ipc_server.lock() {
                    if let Some(srv) = guard.take() {
                        srv.stop();
                    }
                }
                state.kernel.shutdown();
            }
        }
    });
}
