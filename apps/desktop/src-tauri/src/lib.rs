//! Kova v2 minimalist Tauri 2 thin desktop shell.
//!
//! Strict dependency firewall: this crate depends ONLY on `kova-protocol`, `kova-ipc`, and Tauri 2.
//! It never embeds `kova-kernel` and communicates exclusively with the resident `kovad` daemon
//! under `ClientKind::DesktopTrusted`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kova_ipc::{default_kova_home, IpcClient, IpcEndpoint, IpcError, SpawnConfig};
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcErrorCode};
use kova_protocol::{KOVA_VERSION, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tokio::sync::{watch, Mutex};

const EVENT_KOVA_ENVELOPE: &str = "kova://event";
const EVENT_STREAM_STATE: &str = "kova://stream-state";
const EVENT_REQUEST_QUIT: &str = "kova://request-quit";
const EVENT_OPEN_COMMAND_PALETTE: &str = "kova://open-command-palette";

/// Structured RPC/IPC error serialized cleanly across the Tauri command boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcCallError {
    pub kind: String,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcCallError {
    pub fn from_ipc_error(err: IpcError) -> Self {
        match err {
            IpcError::Rpc(rpc_err) => Self {
                kind: "rpc".to_string(),
                code: rpc_error_code_str(rpc_err.code).to_string(),
                message: rpc_err.message,
                data: rpc_err.data,
            },
            IpcError::Disconnected => Self {
                kind: "ipc".to_string(),
                code: "disconnected".to_string(),
                message: "Disconnected from kovad daemon".to_string(),
                data: None,
            },
            IpcError::Timeout(msg) => Self {
                kind: "ipc".to_string(),
                code: "timeout".to_string(),
                message: msg,
                data: None,
            },
            IpcError::SpawnFailed(msg) => Self {
                kind: "ipc".to_string(),
                code: "spawnFailed".to_string(),
                message: msg,
                data: None,
            },
            IpcError::HandshakeFailed(msg) => Self {
                kind: "ipc".to_string(),
                code: "handshakeFailed".to_string(),
                message: msg,
                data: None,
            },
            IpcError::Io(io_err) => Self {
                kind: "ipc".to_string(),
                code: "io".to_string(),
                message: io_err.to_string(),
                data: None,
            },
            IpcError::Protocol(msg) => Self {
                kind: "ipc".to_string(),
                code: "protocol".to_string(),
                message: msg,
                data: None,
            },
        }
    }
}

fn rpc_error_code_str(code: RpcErrorCode) -> &'static str {
    match code {
        RpcErrorCode::InvalidParams => "invalidParams",
        RpcErrorCode::Unauthorized => "unauthorized",
        RpcErrorCode::ApprovalRequired => "approvalRequired",
        RpcErrorCode::ReadOnlyLocked => "readOnlyLocked",
        RpcErrorCode::NotFound => "notFound",
        RpcErrorCode::Conflict => "conflict",
        RpcErrorCode::Timeout => "timeout",
        RpcErrorCode::Internal => "internal",
    }
}

/// Live connection snapshot reported to the frontend shell.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStateInfo {
    pub connected: bool,
    pub kova_home: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub last_seq: u64,
}

/// Stream lifecycle notification sent to the frontend over `kova://stream-state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamStatePayload {
    pub status: String,
    pub last_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_expired: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Host platform and version metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub os: String,
    pub arch: String,
    pub kova_version: String,
    pub protocol_version: String,
}

/// Generated MCP client config snippet for copy-paste onboarding.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientConfigResult {
    pub target: String,
    pub mcp_binary: String,
    pub cli_command: String,
    pub config_json: String,
}

struct DesktopBridgeState {
    spawn_config: SpawnConfig,
    rpc_client: Mutex<Option<Arc<IpcClient>>>,
    last_seq: AtomicU64,
    stream_cancel: Mutex<Option<watch::Sender<bool>>>,
    shutting_down: AtomicBool,
}

impl DesktopBridgeState {
    fn new() -> Self {
        let spawn_config = build_spawn_config();
        Self {
            spawn_config,
            rpc_client: Mutex::new(None),
            last_seq: AtomicU64::new(0),
            stream_cancel: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
        }
    }

    async fn get_or_connect(&self) -> Result<Arc<IpcClient>, IpcError> {
        {
            let guard = self.rpc_client.lock().await;
            if let Some(client) = guard.as_ref() {
                return Ok(Arc::clone(client));
            }
        }
        let fresh = Arc::new(
            IpcClient::connect_or_spawn(ClientKind::DesktopTrusted, self.spawn_config.clone())
                .await?,
        );
        let mut guard = self.rpc_client.lock().await;
        *guard = Some(Arc::clone(&fresh));
        Ok(fresh)
    }

    async fn reset_client(&self) {
        let mut guard = self.rpc_client.lock().await;
        *guard = None;
    }

    async fn connection_info(&self) -> ConnectionStateInfo {
        let guard = self.rpc_client.lock().await;
        if let Some(client) = guard.as_ref() {
            let hello = client.server_hello();
            ConnectionStateInfo {
                connected: true,
                kova_home: self.spawn_config.kova_home.to_string_lossy().into_owned(),
                endpoint: self.spawn_config.endpoint.to_flag_string(),
                daemon_pid: Some(hello.daemon_pid),
                daemon_version: Some(hello.daemon_version.clone()),
                session_id: Some(hello.session_id.clone()),
                last_seq: self.last_seq.load(Ordering::Relaxed),
            }
        } else {
            ConnectionStateInfo {
                connected: false,
                kova_home: self.spawn_config.kova_home.to_string_lossy().into_owned(),
                endpoint: self.spawn_config.endpoint.to_flag_string(),
                daemon_pid: None,
                daemon_version: None,
                session_id: None,
                last_seq: self.last_seq.load(Ordering::Relaxed),
            }
        }
    }
}

fn build_spawn_config() -> SpawnConfig {
    let kova_home = default_kova_home();
    let endpoint = match std::env::var("KOVA_SOCKET") {
        Ok(raw) if !raw.trim().is_empty() => IpcEndpoint::from_override(raw.trim()),
        _ => IpcEndpoint::default_for_home(&kova_home),
    };
    let daemon_bin = std::env::var_os("KOVAD_BIN")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(discover_sibling_kovad);
    SpawnConfig {
        kova_home,
        endpoint,
        daemon_bin,
        startup_timeout: Duration::from_secs(10),
    }
}

fn discover_sibling_kovad() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "kovad.exe" } else { "kovad" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let direct = dir.join(bin_name);
    if direct.is_file() {
        return Some(direct);
    }
    if let Some(parent) = dir.parent() {
        let up = parent.join(bin_name);
        if up.is_file() {
            return Some(up);
        }
    }
    None
}

fn discover_mcp_binary() -> String {
    let bin_name = if cfg!(windows) {
        "kova-mcp.exe"
    } else {
        "kova-mcp"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let direct = dir.join(bin_name);
            if direct.is_file() {
                return direct.to_string_lossy().into_owned();
            }
            if let Some(parent) = dir.parent() {
                let up = parent.join(bin_name);
                if up.is_file() {
                    return up.to_string_lossy().into_owned();
                }
            }
        }
    }
    bin_name.to_string()
}

/// Detects official `modules/` directory (bundled app resources first, then dev workspace)
/// when `KOVA_MODULE_DIRS` is unset, so auto-spawned `kovad` discovers official modules automatically.
fn ensure_module_dirs_env(bundled_resource_dir: Option<&Path>) {
    if std::env::var_os("KOVA_MODULE_DIRS").is_some() {
        return;
    }
    if let Some(res_dir) = bundled_resource_dir {
        let bundled_modules = res_dir.join("modules");
        if bundled_modules
            .join("kova-db")
            .join("module.toml")
            .is_file()
        {
            std::env::set_var("KOVA_MODULE_DIRS", &bundled_modules);
            return;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cursor = exe.parent();
        for _ in 0..5 {
            let Some(dir) = cursor else { break };
            // macOS `.app/Contents/MacOS/kova-desktop` -> `../Resources/modules`
            let mac_res = dir.join("../Resources/modules");
            if mac_res.join("kova-db").join("module.toml").is_file() {
                if let Ok(canon) = std::fs::canonicalize(&mac_res) {
                    std::env::set_var("KOVA_MODULE_DIRS", canon);
                    return;
                }
            }
            let candidate = dir.join("modules");
            if candidate.join("kova-db").join("module.toml").is_file() {
                std::env::set_var("KOVA_MODULE_DIRS", &candidate);
                return;
            }
            cursor = dir.parent();
        }
    }
}

fn is_safe_retry_method(method: &str) -> bool {
    matches!(
        method,
        methods::DAEMON_STATUS
            | methods::WORKSPACE_LIST
            | methods::WORKSPACE_OVERVIEW
            | methods::WORKTREE_LIST
            | methods::SERVICE_LIST
            | methods::SERVICE_LOGS
            | methods::JOB_STATUS
            | methods::CHECK_LIST
            | methods::PTY_LIST
            | methods::PTY_SNAPSHOT
            | methods::PTY_BLOCKS
            | methods::QUERY_SCHEMA_TREE
            | methods::CONNECTION_LIST
            | methods::ARTIFACT_LIST
            | methods::ARTIFACT_GET
            | methods::ARTIFACT_PREVIEW_URL
            | methods::DIAGNOSTIC_LIST
            | methods::REMEDIATION_LIST
            | methods::DOCTOR_RUN
            | methods::SECRET_LIST
            | methods::APPROVAL_LIST
            | methods::AUDIT_LIST
            | methods::MODULE_LIST
            | methods::MODULE_INSPECT
            | methods::MODULE_DETECT
            | methods::MODULE_PREVIEW
            | methods::MODULE_DIFF
            | methods::MCP_TOOLS_LIST
    )
}

async fn start_event_forwarder(app: AppHandle, state: Arc<DesktopBridgeState>, initial_seq: u64) {
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    {
        let mut slot = state.stream_cancel.lock().await;
        if let Some(prev) = slot.take() {
            let _ = prev.send(true);
        }
        *slot = Some(cancel_tx);
    }

    if initial_seq > 0 {
        state.last_seq.store(initial_seq, Ordering::Relaxed);
    }

    tauri::async_runtime::spawn(async move {
        let mut backoff = Duration::from_millis(250);
        loop {
            if *cancel_rx.borrow() || state.shutting_down.load(Ordering::Relaxed) {
                break;
            }

            let from_seq = state.last_seq.load(Ordering::Relaxed).saturating_add(1);
            let connect_res =
                IpcClient::connect_or_spawn(ClientKind::DesktopTrusted, state.spawn_config.clone())
                    .await;

            match connect_res {
                Ok(stream_client) => {
                    backoff = Duration::from_millis(250);
                    let hello = stream_client.server_hello().clone();
                    match stream_client.subscribe_events(from_seq).await {
                        Ok(mut sub) => {
                            let status_str = if sub.cursor_expired {
                                "cursorExpired"
                            } else {
                                "connected"
                            };
                            let _ = app.emit(
                                EVENT_STREAM_STATE,
                                StreamStatePayload {
                                    status: status_str.to_string(),
                                    last_seq: state.last_seq.load(Ordering::Relaxed),
                                    start_seq: Some(sub.start_seq),
                                    cursor_expired: Some(sub.cursor_expired),
                                    daemon_pid: Some(hello.daemon_pid),
                                    daemon_version: Some(hello.daemon_version.clone()),
                                    error: None,
                                },
                            );

                            loop {
                                tokio::select! {
                                    _ = cancel_rx.changed() => {
                                        if *cancel_rx.borrow() {
                                            return;
                                        }
                                    }
                                    maybe_event = sub.recv() => {
                                        match maybe_event {
                                            Some(envelope) => {
                                                state.last_seq.fetch_max(envelope.seq, Ordering::Relaxed);
                                                let _ = app.emit(EVENT_KOVA_ENVELOPE, &envelope);
                                            }
                                            None => {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            let _ = app.emit(
                                EVENT_STREAM_STATE,
                                StreamStatePayload {
                                    status: "reconnecting".to_string(),
                                    last_seq: state.last_seq.load(Ordering::Relaxed),
                                    start_seq: None,
                                    cursor_expired: None,
                                    daemon_pid: None,
                                    daemon_version: None,
                                    error: Some(err.to_string()),
                                },
                            );
                        }
                    }
                }
                Err(err) => {
                    let _ = app.emit(
                        EVENT_STREAM_STATE,
                        StreamStatePayload {
                            status: "disconnected".to_string(),
                            last_seq: state.last_seq.load(Ordering::Relaxed),
                            start_seq: None,
                            cursor_expired: None,
                            daemon_pid: None,
                            daemon_version: None,
                            error: Some(err.to_string()),
                        },
                    );
                }
            }

            if *cancel_rx.borrow() || state.shutting_down.load(Ordering::Relaxed) {
                break;
            }

            state.reset_client().await;
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(Duration::from_secs(3));
        }
    });
}

#[tauri::command]
async fn daemon_rpc(
    state: State<'_, Arc<DesktopBridgeState>>,
    method: String,
    params: Value,
) -> Result<Value, RpcCallError> {
    let client = state
        .get_or_connect()
        .await
        .map_err(RpcCallError::from_ipc_error)?;

    match client.call(&method, params.clone()).await {
        Ok(val) => Ok(val),
        Err(IpcError::Disconnected) => {
            state.reset_client().await;
            if is_safe_retry_method(&method) {
                let reconnected = state
                    .get_or_connect()
                    .await
                    .map_err(RpcCallError::from_ipc_error)?;
                reconnected
                    .call(&method, params)
                    .await
                    .map_err(RpcCallError::from_ipc_error)
            } else {
                Err(RpcCallError::from_ipc_error(IpcError::Disconnected))
            }
        }
        Err(err) => Err(RpcCallError::from_ipc_error(err)),
    }
}

#[tauri::command]
async fn daemon_connection_info(
    state: State<'_, Arc<DesktopBridgeState>>,
) -> Result<ConnectionStateInfo, RpcCallError> {
    Ok(state.connection_info().await)
}

#[tauri::command]
async fn daemon_reconnect(
    app: AppHandle,
    state: State<'_, Arc<DesktopBridgeState>>,
) -> Result<ConnectionStateInfo, RpcCallError> {
    state.reset_client().await;
    let _ = state
        .get_or_connect()
        .await
        .map_err(RpcCallError::from_ipc_error)?;
    let last_seq = state.last_seq.load(Ordering::Relaxed);
    start_event_forwarder(app, Arc::clone(&state), last_seq).await;
    Ok(state.connection_info().await)
}

#[tauri::command]
async fn daemon_subscribe_from(
    app: AppHandle,
    state: State<'_, Arc<DesktopBridgeState>>,
    from_seq: u64,
) -> Result<ConnectionStateInfo, RpcCallError> {
    let _ = state
        .get_or_connect()
        .await
        .map_err(RpcCallError::from_ipc_error)?;
    start_event_forwarder(app, Arc::clone(&state), from_seq).await;
    Ok(state.connection_info().await)
}

/// Closes the desktop shell WITHOUT stopping `kovad` or any running services/terminals/sessions.
#[tauri::command]
async fn desktop_close_keep_daemon(
    app: AppHandle,
    state: State<'_, Arc<DesktopBridgeState>>,
) -> Result<(), String> {
    state.shutting_down.store(true, Ordering::Relaxed);
    if let Some(tx) = state.stream_cancel.lock().await.take() {
        let _ = tx.send(true);
    }
    app.exit(0);
    Ok(())
}

/// Explicitly stops `kovad` (reverse-DAG graceful teardown) and exits Kova cleanly.
#[tauri::command]
async fn daemon_quit_app(
    app: AppHandle,
    state: State<'_, Arc<DesktopBridgeState>>,
) -> Result<(), RpcCallError> {
    state.shutting_down.store(true, Ordering::Relaxed);
    if let Some(tx) = state.stream_cancel.lock().await.take() {
        let _ = tx.send(true);
    }

    if let Ok(client) = state.get_or_connect().await {
        let _ = client
            .call_with_timeout(methods::DAEMON_SHUTDOWN, json!({}), Duration::from_secs(10))
            .await;
    }

    // Give kovad a brief window to finish graceful teardown before app exits.
    tokio::time::sleep(Duration::from_millis(150)).await;
    app.exit(0);
    Ok(())
}

/// Opens a file at an optional `line:col` in the user's preferred external IDE (strictly vectorized).
#[tauri::command]
fn open_in_ide(
    file_path: String,
    line: Option<u32>,
    col: Option<u32>,
    preferred_ide: Option<String>,
) -> Result<String, String> {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return Err("file path must not be empty".to_string());
    }

    let ide = preferred_ide
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("KOVA_IDE").ok())
        .or_else(|| std::env::var("VISUAL").ok())
        .or_else(|| std::env::var("EDITOR").ok());

    if let Some(editor) = ide {
        let args = build_ide_args(&editor, trimmed, line, col);
        Command::new(&editor)
            .args(&args)
            .spawn()
            .map_err(|e| format!("failed launching IDE `{editor}`: {e}"))?;
        return Ok(format!("{editor} {}", args.join(" ")));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("failed launching macOS open: {e}"))?;
        Ok(format!("open {trimmed}"))
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("failed launching xdg-open: {e}"))?;
        Ok(format!("xdg-open {trimmed}"))
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("failed launching explorer.exe: {e}"))?;
        Ok(format!("explorer.exe {trimmed}"))
    }
}

/// Reveals a file or directory in the host OS file manager (strictly vectorized).
#[tauri::command]
fn reveal_in_file_manager(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_string());
    }
    let target = Path::new(trimmed);

    #[cfg(target_os = "macos")]
    {
        let args: Vec<&str> = if target.is_file() {
            vec!["-R", trimmed]
        } else {
            vec![trimmed]
        };
        Command::new("open")
            .args(&args)
            .spawn()
            .map_err(|e| format!("failed revealing in Finder: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        let args: Vec<String> = if target.is_file() {
            vec![format!("/select,{trimmed}")]
        } else {
            vec![trimmed.to_string()]
        };
        Command::new("explorer.exe")
            .args(&args)
            .spawn()
            .map_err(|e| format!("failed revealing in Explorer: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let dir = if target.is_file() {
            target
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| trimmed.to_string())
        } else {
            trimmed.to_string()
        };
        Command::new("xdg-open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("failed revealing in file manager: {e}"))?;
        Ok(())
    }
}

#[tauri::command]
fn get_mcp_client_config(target: String) -> Result<McpClientConfigResult, String> {
    let normalized = normalize_mcp_target(&target)?;
    let mcp_bin = discover_mcp_binary();

    // Prefer executing `kova-mcp --print-config <target>` when binary exists locally;
    // fall back to exact matching JSON template otherwise.
    let config_json = if Path::new(&mcp_bin).is_file() {
        Command::new(&mcp_bin)
            .args(["--print-config", normalized])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| build_mcp_config_json(normalized, &mcp_bin))
    } else {
        build_mcp_config_json(normalized, &mcp_bin)
    };

    Ok(McpClientConfigResult {
        target: normalized.to_string(),
        mcp_binary: mcp_bin,
        cli_command: format!("kova-mcp --print-config {normalized}"),
        config_json,
    })
}

#[tauri::command]
fn get_platform_info() -> PlatformInfo {
    PlatformInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        kova_version: KOVA_VERSION.to_string(),
        protocol_version: PROTOCOL_VERSION.to_string(),
    }
}

pub fn build_ide_args(
    editor: &str,
    file_path: &str,
    line: Option<u32>,
    col: Option<u32>,
) -> Vec<String> {
    let location = match (line, col) {
        (Some(l), Some(c)) => format!("{file_path}:{l}:{c}"),
        (Some(l), None) => format!("{file_path}:{l}"),
        _ => file_path.to_string(),
    };
    let lower = editor.to_ascii_lowercase();
    if lower.ends_with("code")
        || lower.ends_with("code.exe")
        || lower.ends_with("cursor")
        || lower.ends_with("cursor.exe")
        || lower.ends_with("windsurf")
        || lower.ends_with("zed")
    {
        vec!["--goto".to_string(), location]
    } else if lower.ends_with("idea")
        || lower.ends_with("webstorm")
        || lower.ends_with("pycharm")
        || lower.ends_with("rustrover")
    {
        let mut args = Vec::new();
        if let Some(l) = line {
            args.push("--line".to_string());
            args.push(l.to_string());
        }
        if let Some(c) = col {
            args.push("--column".to_string());
            args.push(c.to_string());
        }
        args.push(file_path.to_string());
        args
    } else {
        vec![file_path.to_string()]
    }
}

pub fn normalize_mcp_target(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude-code" | "claudecode" | "claude" => Ok("claude-code"),
        "codex" => Ok("codex"),
        "cursor" => Ok("cursor"),
        "antigravity" => Ok("antigravity"),
        "generic" => Ok("generic"),
        other => Err(format!(
            "unsupported MCP target `{other}` (expected claude-code|codex|cursor|antigravity|generic)"
        )),
    }
}

pub fn build_mcp_config_json(target: &str, exe: &str) -> String {
    let cfg = match target {
        "claude-code" => json!({
            "mcpServers": {
                "kova": {
                    "type": "stdio",
                    "command": exe,
                    "args": []
                }
            }
        }),
        "codex" => json!({
            "mcp_servers": {
                "kova": {
                    "command": exe,
                    "args": []
                }
            }
        }),
        _ => json!({
            "mcpServers": {
                "kova": {
                    "command": exe,
                    "args": []
                }
            }
        }),
    };
    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".to_string())
}

fn build_app_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let cmd_palette = MenuItemBuilder::with_id("open-command-palette", "Command Palette…")
        .accelerator("CmdOrCtrl+K")
        .build(app)?;
    let close_keep = MenuItemBuilder::with_id(
        "close-window-keep-daemon",
        "Close Window (Keep Daemon Running)",
    )
    .accelerator("CmdOrCtrl+W")
    .build(app)?;
    let quit_kova = MenuItemBuilder::with_id("quit-kova", "Quit Kova…")
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;

    let kova_submenu = SubmenuBuilder::new(app, "Kova")
        .item(&cmd_palette)
        .separator()
        .item(&close_keep)
        .separator()
        .item(&quit_kova)
        .build()?;

    let edit_submenu = SubmenuBuilder::new(app, "Edit")
        .item(&PredefinedMenuItem::undo(app, None)?)
        .item(&PredefinedMenuItem::redo(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?)
        .build()?;

    MenuBuilder::new(app)
        .item(&kova_submenu)
        .item(&edit_submenu)
        .build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    ensure_module_dirs_env(None);
    let bridge_state = Arc::new(DesktopBridgeState::new());

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&bridge_state))
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Ok(res_dir) = app.path().resource_dir() {
                ensure_module_dirs_env(Some(&res_dir));
            }
            if let Ok(menu) = build_app_menu(&handle) {
                let _ = app.set_menu(menu);
            }

            let state_clone = Arc::clone(&bridge_state);
            let stream_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                start_event_forwarder(stream_handle, state_clone, 0).await;
            });

            Ok(())
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open-command-palette" => {
                let _ = app.emit(EVENT_OPEN_COMMAND_PALETTE, json!({}));
            }
            "close-window-keep-daemon" => {
                // Closing window preserves resident `kovad` and all managed services/PTYs/sessions.
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.close();
                }
            }
            "quit-kova" => {
                // Ask frontend to show QuitConfirmModal with live resource inventory before daemon.shutdown.
                let _ = app.emit(EVENT_REQUEST_QUIT, json!({}));
            }
            _ => {}
        })
        .on_window_event(|_window, event| {
            // Closing the window MUST NEVER stop `kovad`; `kovad` runs detached in its own process group.
            if let WindowEvent::CloseRequested { .. } = event {
                // Allow window to close cleanly while `kovad` remains running.
            }
        })
        .invoke_handler(tauri::generate_handler![
            daemon_rpc,
            daemon_connection_info,
            daemon_reconnect,
            daemon_subscribe_from,
            desktop_close_keep_daemon,
            daemon_quit_app,
            open_in_ide,
            reveal_in_file_manager,
            get_mcp_client_config,
            get_platform_info,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Kova desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use kova_protocol::rpc::RpcError;

    #[test]
    fn rpc_call_error_preserves_approval_and_readonly_codes() {
        let approval_err = RpcCallError::from_ipc_error(IpcError::Rpc(
            RpcError::approval_required("Needs approval", "apr-999"),
        ));
        assert_eq!(approval_err.kind, "rpc");
        assert_eq!(approval_err.code, "approvalRequired");
        assert_eq!(
            approval_err
                .data
                .as_ref()
                .and_then(|v| v.get("approvalId"))
                .and_then(|v| v.as_str()),
            Some("apr-999")
        );

        let ro_err = RpcCallError::from_ipc_error(IpcError::Rpc(RpcError::read_only_locked(
            "Prod connection locked",
        )));
        assert_eq!(ro_err.code, "readOnlyLocked");
    }

    #[test]
    fn mcp_config_templates_match_all_five_clients() {
        for target in ["claude-code", "codex", "cursor", "antigravity", "generic"] {
            let norm = normalize_mcp_target(target).expect("valid target");
            let rendered = build_mcp_config_json(norm, "/usr/local/bin/kova-mcp");
            let parsed: Value = serde_json::from_str(&rendered).expect("valid JSON");
            if norm == "codex" {
                assert_eq!(
                    parsed["mcp_servers"]["kova"]["command"],
                    "/usr/local/bin/kova-mcp"
                );
            } else {
                assert_eq!(
                    parsed["mcpServers"]["kova"]["command"],
                    "/usr/local/bin/kova-mcp"
                );
            }
            if norm == "claude-code" {
                assert_eq!(parsed["mcpServers"]["kova"]["type"], "stdio");
            }
        }
        assert!(normalize_mcp_target("unknown-client").is_err());
    }

    #[test]
    fn ide_args_are_strictly_vectorized_without_shell_injection() {
        let vs = build_ide_args("code", "/tmp/my file.rs", Some(42), Some(7));
        assert_eq!(vs, vec!["--goto", "/tmp/my file.rs:42:7"]);

        let jb = build_ide_args("rustrover", "/tmp/main.rs", Some(12), None);
        assert_eq!(jb, vec!["--line", "12", "/tmp/main.rs"]);

        let plain = build_ide_args("nvim", "/tmp/a;rm -rf /", Some(1), None);
        assert_eq!(plain, vec!["/tmp/a;rm -rf /"]);
    }

    #[test]
    fn safe_retry_excludes_mutating_methods() {
        assert!(is_safe_retry_method(methods::DAEMON_STATUS));
        assert!(is_safe_retry_method(methods::WORKSPACE_OVERVIEW));
        assert!(!is_safe_retry_method(methods::QUERY_EXECUTE));
        assert!(!is_safe_retry_method(methods::REMEDIATION_APPLY));
        assert!(!is_safe_retry_method(methods::DAEMON_SHUTDOWN));
    }
}
