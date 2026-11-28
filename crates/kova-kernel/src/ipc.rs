use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::convert::{ConvertRequest, TranspileRequest};
use crate::diagnostics::{strip_ansi, DiagnosticSeverity, DiagnosticsStore};
use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent};
use crate::fs as kfs;
use crate::hardware::FlashLeaseRequest;
use crate::platform;
use crate::preview::{self, PreviewOptions, PreviewPayload};
use crate::service::{ServiceInfo, ServiceStatus};
use crate::{ExecutionScope, KovaKernel};

// ============================================================================
// Token Budget Constants (bytes)
// ============================================================================

pub const BUDGET_WORKSPACE_OVERVIEW: usize = 8 * 1024;
pub const BUDGET_DIAGNOSTICS_ERRORS: usize = 16 * 1024;
pub const BUDGET_FILE_PREVIEW: usize = 24 * 1024;
pub const BUDGET_GIT_CONTEXT: usize = 24 * 1024;
pub const BUDGET_DOC_DIFF: usize = 24 * 1024;
pub const BUDGET_DOC_CONVERT: usize = 8 * 1024;
pub const BUDGET_SERVICE_MANAGE: usize = 16 * 1024;
pub const BUDGET_TERMINAL_SNAPSHOT: usize = 16 * 1024;
pub const BUDGET_HARDWARE_SERIAL: usize = 16 * 1024;

// ============================================================================
// UTF-8 Safe Truncation & Token Budget Enforcement
// ============================================================================

/// Truncates a UTF-8 string strictly at a valid character boundary so the returned
/// string is guaranteed to be `<= max_bytes` bytes. Never panics on multi-byte UTF-8.
pub fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

/// Ensures the compact JSON serialization of `val` fits strictly within `max_bytes`.
/// When truncation is required, shrinks bulky text/array fields deterministically and
/// sets `"truncated": true` in the returned JSON object.
pub fn enforce_json_byte_budget(mut val: Value, max_bytes: usize) -> Value {
    if max_bytes < 64 {
        return json!({"truncated": true});
    }
    if compact_json_len(&val) <= max_bytes {
        return val;
    }

    if let Some(obj) = val.as_object_mut() {
        obj.insert("truncated".into(), Value::Bool(true));

        // Phase 1: shrink large primary text fields first
        const TEXT_FIELDS: &[&str] = &[
            "content",
            "diff",
            "unifiedDiff",
            "text",
            "stdout",
            "stderr",
            "bootLogTail",
            "stat",
            "previewMarkdown",
            "summary",
            "rawText",
        ];

        for _ in 0..8 {
            let current_len = compact_json_len_obj(obj);
            if current_len <= max_bytes {
                return val;
            }
            let excess = current_len - max_bytes;

            // Find the largest text field
            let largest_key = TEXT_FIELDS
                .iter()
                .filter_map(|k| {
                    obj.get(*k)
                        .and_then(Value::as_str)
                        .map(|s| (*k, s.len()))
                })
                .filter(|(_, len)| *len > 64)
                .max_by_key(|(_, len)| *len);

            if let Some((key, cur_len)) = largest_key {
                // Account for JSON escaping overhead (~1.15x) + small margin
                let shrink_by = ((excess as f64) * 1.15).ceil() as usize + 64;
                let target_len = cur_len.saturating_sub(shrink_by).max(32);
                if target_len < cur_len {
                    if let Some(s) = obj.get(key).and_then(Value::as_str) {
                        let (cut, _) = truncate_utf8_bytes(s, target_len);
                        obj.insert(key.to_string(), Value::String(cut));
                        continue;
                    }
                }
            }

            // Phase 2: trim array fields (keep tail for logs, keep head for others)
            const ARRAY_FIELDS: &[&str] = &[
                "logs",
                "errors",
                "items",
                "files",
                "recentCommits",
                "commits",
                "structuredChanges",
                "entries",
                "topEntries",
                "services",
                "ports",
                "toolchains",
                "sessions",
                "headings",
                "sections",
                "topSymbols",
                "pins",
                "tables",
                "rows",
                "warnings",
            ];

            let mut trimmed_any = false;
            for key in ARRAY_FIELDS {
                if let Some(arr) = obj.get_mut(*key).and_then(Value::as_array_mut) {
                    if arr.len() > 1 {
                        let keep = (arr.len() / 2).max(1);
                        if *key == "logs" {
                            let drop_n = arr.len() - keep;
                            arr.drain(0..drop_n);
                        } else {
                            arr.truncate(keep);
                        }
                        trimmed_any = true;
                        break;
                    }
                }
            }
            if trimmed_any {
                continue;
            }

            // Phase 3: shrink nested object string/array fields (e.g. `changes.staged`, `services.items`)
            let mut shrank_nested = false;
            for (_, v) in obj.iter_mut() {
                if shrink_nested_value(v) {
                    shrank_nested = true;
                    break;
                }
            }
            if !shrank_nested {
                break;
            }
        }
    }

    if compact_json_len(&val) <= max_bytes {
        return val;
    }

    // Final guarantee: compact fallback envelope strictly within `max_bytes`
    let raw = serde_json::to_string(&val).unwrap_or_default();
    let overhead = 96usize;
    let allowance = max_bytes.saturating_sub(overhead);
    let (excerpt, _) = truncate_utf8_bytes(&raw, allowance.min(raw.len()));
    let mut fallback = json!({
        "truncated": true,
        "maxBytes": max_bytes,
        "excerpt": excerpt,
    });
    while compact_json_len(&fallback) > max_bytes {
        let cur = fallback["excerpt"].as_str().unwrap_or("");
        if cur.is_empty() {
            return json!({"truncated": true});
        }
        let next_len = cur.len() / 2;
        let (cut, _) = truncate_utf8_bytes(cur, next_len);
        fallback["excerpt"] = Value::String(cut);
    }
    fallback
}

fn compact_json_len(val: &Value) -> usize {
    serde_json::to_string(val).map(|s| s.len()).unwrap_or(usize::MAX)
}

fn compact_json_len_obj(obj: &Map<String, Value>) -> usize {
    serde_json::to_string(obj).map(|s| s.len()).unwrap_or(usize::MAX)
}

fn shrink_nested_value(v: &mut Value) -> bool {
    match v {
        Value::String(s) if s.len() > 160 => {
            let (cut, _) = truncate_utf8_bytes(s, s.len() / 2);
            *s = cut;
            true
        }
        Value::Array(arr) if arr.len() > 2 => {
            arr.truncate((arr.len() / 2).max(1));
            true
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                if shrink_nested_value(item) {
                    return true;
                }
            }
            false
        }
        Value::Object(map) => {
            for (_, val) in map.iter_mut() {
                if shrink_nested_value(val) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

// ============================================================================
// Cross-Platform Local IPC Endpoint Resolution (Zero TCP Exposure)
// ============================================================================

/// Resolves the platform-native local IPC endpoint for a given Kova home directory.
/// - Unix: `{home_dir}/kova.sock` (Unix Domain Socket, permissions `0600`)
/// - Windows: `\\.\pipe\kova-host-<username>` (Windows Named Pipe, current-user scoped)
pub fn default_ipc_endpoint(home_dir: &Path) -> String {
    #[cfg(unix)]
    {
        home_dir.join("kova.sock").to_string_lossy().into_owned()
    }

    #[cfg(windows)]
    {
        use sha2::{Digest, Sha256};

        let raw_user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".into());
        let sanitized: String = raw_user
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(32)
            .collect();
        let user = if sanitized.is_empty() {
            "user".to_string()
        } else {
            sanitized
        };

        let is_default_home = platform::default_home_dir()
            .ok()
            .map(|d| d == home_dir)
            .unwrap_or(true);

        if is_default_home {
            format!(r"\\.\pipe\kova-host-{user}")
        } else {
            let mut hasher = Sha256::new();
            hasher.update(home_dir.to_string_lossy().as_bytes());
            let digest = hasher.finalize();
            let suffix = format!(
                "{:02x}{:02x}{:02x}{:02x}",
                digest[0], digest[1], digest[2], digest[3]
            );
            format!(r"\\.\pipe\kova-host-{user}-{suffix}")
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        home_dir.join("kova.sock").to_string_lossy().into_owned()
    }
}

// ============================================================================
// Shared IPC Telemetry, Tool Metadata & AI Agent Config Generator
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcHostStatus {
    pub online: bool,
    pub endpoint: String,
    pub pid: u32,
    pub version: String,
    pub mode: String,
    pub total_requests: u64,
    pub active_clients: usize,
    pub last_request_at: Option<String>,
    pub last_method: Option<String>,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolSummary {
    pub name: String,
    pub ipc_method: String,
    pub max_bytes: usize,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientConfig {
    pub client: String,
    pub display_name: String,
    pub config_format: String, // "json" | "toml"
    pub config_path_hint: String,
    pub snippet: String,
    pub cli_command: Option<String>,
    pub verify_command: String,
    pub notes: String,
}

/// Returns the canonical 9 high-density MCP tools exposed by `kova-mcp`.
pub fn list_mcp_tool_summaries() -> Vec<McpToolSummary> {
    vec![
        McpToolSummary {
            name: "kova_workspace_overview".into(),
            ipc_method: "workspace_overview".into(),
            max_bytes: BUDGET_WORKSPACE_OVERVIEW,
            summary: "一次获取项目 DNA、顶层目录、Git 摘要、服务健康、报错计数与串口概览".into(),
        },
        McpToolSummary {
            name: "kova_diagnostics_errors".into(),
            ipc_method: "diagnostics_errors".into(),
            max_bytes: BUDGET_DIAGNOSTICS_ERRORS,
            summary: "获取指纹去重后的结构化编译/运行报错及关键 5 行堆栈".into(),
        },
        McpToolSummary {
            name: "kova_file_preview".into(),
            ipc_method: "file_preview".into(),
            max_bytes: BUDGET_FILE_PREVIEW,
            summary: "只读分页预览代码、结构化数据以及 DOCX/XLSX/PPTX/PDF/ELF/.ioc/SQLite 摘要".into(),
        },
        McpToolSummary {
            name: "kova_git_context".into(),
            ipc_method: "git_context".into(),
            max_bytes: BUDGET_GIT_CONTEXT,
            summary: "获取精简 Git 分支、变更统计 (+n/-n)、提交历史或定向单文件 Diff".into(),
        },
        McpToolSummary {
            name: "kova_doc_diff".into(),
            ipc_method: "doc_diff".into(),
            max_bytes: BUDGET_DOC_DIFF,
            summary: "零工作树污染对比 DOCX/XLSX/PPTX/PDF/MD/JSON/YAML/CSV 的 Git 版本差异".into(),
        },
        McpToolSummary {
            name: "kova_doc_convert".into(),
            ipc_method: "doc_convert".into(),
            max_bytes: BUDGET_DOC_CONVERT,
            summary: "执行文档格式转换或结构化转译（JSON/YAML/CSV/SQL → Markdown/DOCX/HTML）".into(),
        },
        McpToolSummary {
            name: "kova_service_manage".into(),
            ipc_method: "service_manage".into(),
            max_bytes: BUDGET_SERVICE_MANAGE,
            summary: "列举/启停/重启前后端与 Docker 服务，或读取剥离 ANSI 的最近服务日志".into(),
        },
        McpToolSummary {
            name: "kova_terminal_snapshot".into(),
            ipc_method: "terminal_snapshot".into(),
            max_bytes: BUDGET_TERMINAL_SNAPSHOT,
            summary: "列出活跃内置 PTY 终端或读取已剥离 ANSI 控制码的最近 N 行输出".into(),
        },
        McpToolSummary {
            name: "kova_hardware_serial".into(),
            ipc_method: "hardware_serial".into(),
            max_bytes: BUDGET_HARDWARE_SERIAL,
            summary: "探测当前 OS 串口与硬件工具链、读取串口日志或在 confirm 授权下执行租约烧录采样".into(),
        },
    ]
}

/// Generates ready-to-paste MCP configuration snippets for major AI Agent clients.
pub fn generate_mcp_client_config(client: &str, binary_path: &str) -> KernelResult<McpClientConfig> {
    let norm = client.trim().to_lowercase();
    let bin = binary_path.trim();
    if bin.is_empty() {
        return Err(KernelError::InvalidInput("kova-mcp 二进制路径不能为空".into()));
    }

    let std_json_obj = json!({
        "mcpServers": {
            "kova": {
                "command": bin,
                "args": []
            }
        }
    });
    let std_json = serde_json::to_string_pretty(&std_json_obj)
        .map_err(|e| KernelError::Internal(format!("JSON 序列化失败: {e}")))?;

    let quoted_bin = shell_quote_arg(bin);
    let verify_command = format!("{quoted_bin} --self-check");

    match norm.as_str() {
        "claude" | "claude-code" | "claudecode" => Ok(McpClientConfig {
            client: "claude".into(),
            display_name: "Claude Code".into(),
            config_format: "json".into(),
            config_path_hint: "项目根目录 .mcp.json（或直接运行下方 CLI 命令）".into(),
            snippet: std_json,
            cli_command: Some(format!("claude mcp add kova -- {quoted_bin}")),
            verify_command,
            notes: "推荐使用 `claude mcp add` 一键写入，或将 JSON 片段放入项目根目录 `.mcp.json`；桌面端运行时自动共享实时服务/终端/串口上下文。".into(),
        }),
        "codex" | "openai-codex" => {
            // serde_json string serialization is valid TOML basic string escaping
            let toml_cmd = serde_json::to_string(bin)
                .map_err(|e| KernelError::Internal(format!("TOML 编码失败: {e}")))?;
            let toml_snippet = format!("[mcp_servers.kova]\ncommand = {toml_cmd}\nargs = []\n");
            Ok(McpClientConfig {
                client: "codex".into(),
                display_name: "OpenAI Codex".into(),
                config_format: "toml".into(),
                config_path_hint: "~/.codex/config.toml".into(),
                snippet: toml_snippet,
                cli_command: Some(format!("codex mcp add kova -- {quoted_bin}")),
                verify_command,
                notes: "将 TOML 段落追加到 `~/.codex/config.toml` 或运行 `codex mcp add`；Codex 启动后即可调用全部 9 个省 Token Kova 工具。".into(),
            })
        }
        "antigravity" | "agy" => Ok(McpClientConfig {
            client: "antigravity".into(),
            display_name: "Antigravity".into(),
            config_format: "json".into(),
            config_path_hint: "~/.gemini/antigravity/mcp_config.json（或设置 → MCP Servers）".into(),
            snippet: std_json,
            cli_command: None,
            verify_command,
            notes: "在 Antigravity 的 MCP Servers 配置中粘贴该 JSON；支持标准 stdio 传输，日志严格隔离到 stderr。".into(),
        }),
        "cursor" => Ok(McpClientConfig {
            client: "cursor".into(),
            display_name: "Cursor".into(),
            config_format: "json".into(),
            config_path_hint: "项目 .cursor/mcp.json 或全局 ~/.cursor/mcp.json".into(),
            snippet: std_json,
            cli_command: None,
            verify_command,
            notes: "粘贴到 `.cursor/mcp.json` 后在 Cursor Settings → Tools & MCP 中刷新即可启用 Kova 上下文工具。".into(),
        }),
        "dsh" => Ok(McpClientConfig {
            client: "dsh".into(),
            display_name: "dsh".into(),
            config_format: "json".into(),
            config_path_hint: "dsh MCP 配置文件（mcpServers 节）".into(),
            snippet: std_json,
            cli_command: None,
            verify_command,
            notes: "将 `kova` 条目合并到 dsh 的 `mcpServers` 配置中，通过标准 stdio JSON-RPC 2.0 通信。".into(),
        }),
        "generic" | "stdio" => Ok(McpClientConfig {
            client: "generic".into(),
            display_name: "通用 stdio MCP 客户端".into(),
            config_format: "json".into(),
            config_path_hint: "任意支持 MCP stdio (2024-11-05 / 2025-11-25) 的客户端配置".into(),
            snippet: std_json,
            cli_command: None,
            verify_command,
            notes: "使用 `command` 直接启动 `kova-mcp`，无需任何网络端口。桌面端在线时走本地 IPC 共享态，离线时自动回退无头模式。".into(),
        }),
        other => Err(KernelError::InvalidInput(format!(
            "不支持的客户端类型 '{other}'，可选值：claude, codex, antigravity, cursor, dsh, generic"
        ))),
    }
}

fn shell_quote_arg(arg: &str) -> String {
    if arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':'))
    {
        arg.to_string()
    } else {
        format!("\"{}\"", arg.replace('"', "\\\""))
    }
}

// ============================================================================
// Shared IPC Server Stats & Lifecycle
// ============================================================================

pub struct IpcStats {
    pub total_requests: AtomicU64,
    pub active_clients: AtomicUsize,
    pub last_request_at: Mutex<Option<String>>,
    pub last_method: Mutex<Option<String>>,
    pub started_at: String,
    pub endpoint: String,
}

impl IpcStats {
    fn new(endpoint: String) -> Self {
        Self {
            total_requests: AtomicU64::new(0),
            active_clients: AtomicUsize::new(0),
            last_request_at: Mutex::new(None),
            last_method: Mutex::new(None),
            started_at: Utc::now().to_rfc3339(),
            endpoint,
        }
    }

    fn record_request(&self, method: &str, events: &EventBus) {
        let total = self.total_requests.fetch_add(1, Ordering::Relaxed) + 1;
        let active = self.active_clients.load(Ordering::Relaxed);
        let ts = Utc::now().to_rfc3339();
        if let Ok(mut g) = self.last_request_at.lock() {
            *g = Some(ts.clone());
        }
        if let Ok(mut g) = self.last_method.lock() {
            *g = Some(method.to_string());
        }
        events.emit(KernelEvent::McpActivity {
            method: method.to_string(),
            total_requests: total,
            active_clients: active,
            timestamp: ts,
        });
    }

    pub fn snapshot(&self, online: bool) -> IpcHostStatus {
        IpcHostStatus {
            online,
            endpoint: self.endpoint.clone(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            mode: if online {
                "desktop-host".to_string()
            } else {
                "standalone".to_string()
            },
            total_requests: self.total_requests.load(Ordering::Relaxed),
            active_clients: self.active_clients.load(Ordering::Relaxed),
            last_request_at: self.last_request_at.lock().ok().and_then(|g| g.clone()),
            last_method: self.last_method.lock().ok().and_then(|g| g.clone()),
            started_at: self.started_at.clone(),
        }
    }
}

struct ActiveClientGuard(Arc<IpcStats>);
impl ActiveClientGuard {
    fn enter(stats: Arc<IpcStats>) -> Self {
        stats.active_clients.fetch_add(1, Ordering::Relaxed);
        Self(stats)
    }
}
impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        self.0.active_clients.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Local shared-host JSON-RPC 2.0 NDJSON IPC server.
/// Binds ONLY to a local Unix Domain Socket (`0600`) on Unix or Named Pipe on Windows.
pub struct IpcServer {
    endpoint: String,
    stop_flag: Arc<AtomicBool>,
    stats: Arc<IpcStats>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
    #[cfg(unix)]
    owns_socket: AtomicBool,
    #[cfg(windows)]
    shutdown_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
}

impl IpcServer {
    pub fn start(kernel: Arc<KovaKernel>) -> KernelResult<Self> {
        let endpoint = default_ipc_endpoint(&kernel.paths().home_dir);
        Self::start_at(kernel, endpoint)
    }

    #[cfg(unix)]
    pub fn start_at(kernel: Arc<KovaKernel>, endpoint: String) -> KernelResult<Self> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{UnixListener, UnixStream};

        let socket_path = PathBuf::from(&endpoint);
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Clean up stale socket if no live host is listening
        if socket_path.exists() {
            match UnixStream::connect(&socket_path) {
                Ok(_) => {
                    return Err(KernelError::Execution(format!(
                        "本地 IPC 宿主已在运行：{endpoint}"
                    )));
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&socket_path);
                }
            }
        }

        let listener = UnixListener::bind(&socket_path).map_err(|e| {
            KernelError::Io(std::io::Error::new(
                e.kind(),
                format!("绑定本地 Unix Socket 失败 ({endpoint}): {e}"),
            ))
        })?;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(IpcStats::new(endpoint.clone()));

        let stop_bg = Arc::clone(&stop_flag);
        let stats_bg = Arc::clone(&stats);
        let kernel_bg = Arc::clone(&kernel);

        let handle = std::thread::Builder::new()
            .name("kova-ipc-server".into())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let k = Arc::clone(&kernel_bg);
                            let s = Arc::clone(&stats_bg);
                            let sf = Arc::clone(&stop_bg);
                            let _ = std::thread::Builder::new()
                                .name("kova-ipc-conn".into())
                                .spawn(move || {
                                    handle_unix_connection(stream, k, s, sf);
                                });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => {
                            if stop_bg.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            })
            .map_err(|e| KernelError::Internal(format!("无法启动 IPC 监听线程: {e}")))?;

        Ok(Self {
            endpoint,
            stop_flag,
            stats,
            accept_thread: Mutex::new(Some(handle)),
            owns_socket: AtomicBool::new(true),
        })
    }

    #[cfg(windows)]
    pub fn start_at(kernel: Arc<KovaKernel>, endpoint: String) -> KernelResult<Self> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};
        use tokio::net::windows::named_pipe::ServerOptions;

        // Verify we can bind the first pipe instance synchronously before returning Ok
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| KernelError::Internal(format!("无法初始化 Windows IPC 运行时: {e}")))?;

        let first_server = rt.block_on(async {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&endpoint)
        })
        .map_err(|e| {
            KernelError::Execution(format!("创建 Windows Named Pipe 失败 ({endpoint}): {e}"))
        })?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(IpcStats::new(endpoint.clone()));
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

        let stop_bg = Arc::clone(&stop_flag);
        let stats_bg = Arc::clone(&stats);
        let kernel_bg = Arc::clone(&kernel);
        let ep_bg = endpoint.clone();

        let handle = std::thread::Builder::new()
            .name("kova-ipc-server".into())
            .spawn(move || {
                rt.block_on(async move {
                    let mut server = first_server;
                    loop {
                        let connected = tokio::select! {
                            res = server.connect() => res,
                            _ = shutdown_rx.changed() => break,
                        };
                        if stop_bg.load(Ordering::Relaxed) {
                            break;
                        }
                        if connected.is_err() {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }

                        let client_pipe = server;
                        // Immediately create the next pipe instance for subsequent clients
                        match ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&ep_bg)
                        {
                            Ok(next) => server = next,
                            Err(_) => break,
                        }

                        let k = Arc::clone(&kernel_bg);
                        let s = Arc::clone(&stats_bg);
                        let mut conn_shutdown = shutdown_rx.clone();
                        tokio::spawn(async move {
                            let _guard = ActiveClientGuard::enter(Arc::clone(&s));
                            let (reader, mut writer) = tokio::io::split(client_pipe);
                            let mut lines = TokioBufReader::new(reader).lines();
                            loop {
                                let line_res = tokio::select! {
                                    res = lines.next_line() => res,
                                    _ = conn_shutdown.changed() => break,
                                };
                                let Ok(Some(line)) = line_res else {
                                    break;
                                };
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let k2 = Arc::clone(&k);
                                let s2 = Arc::clone(&s);
                                let req_line = trimmed.to_string();
                                let resp_line = tokio::task::spawn_blocking(move || {
                                    process_ipc_jsonrpc_line(&k2, &s2, &req_line)
                                })
                                .await
                                .unwrap_or_else(|e| {
                                    serde_json::to_string(&json!({
                                        "jsonrpc": "2.0",
                                        "id": Value::Null,
                                        "error": { "code": -32603, "message": e.to_string() }
                                    }))
                                    .unwrap_or_default()
                                });
                                if writer.write_all(resp_line.as_bytes()).await.is_err()
                                    || writer.write_all(b"\n").await.is_err()
                                    || writer.flush().await.is_err()
                                {
                                    break;
                                }
                            }
                        });
                    }
                });
            })
            .map_err(|e| KernelError::Internal(format!("无法启动 Windows IPC 线程: {e}")))?;

        Ok(Self {
            endpoint,
            stop_flag,
            stats,
            accept_thread: Mutex::new(Some(handle)),
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn status(&self) -> IpcHostStatus {
        let online = !self.stop_flag.load(Ordering::Relaxed);
        self.stats.snapshot(online)
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);

        #[cfg(windows)]
        {
            if let Ok(mut guard) = self.shutdown_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(true);
                }
            }
        }

        if let Ok(mut guard) = self.accept_thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }

        #[cfg(unix)]
        {
            if self.owns_socket.swap(false, Ordering::SeqCst) {
                let _ = std::fs::remove_file(&self.endpoint);
            }
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
fn handle_unix_connection(
    stream: std::os::unix::net::UnixStream,
    kernel: Arc<KovaKernel>,
    stats: Arc<IpcStats>,
    stop_flag: Arc<AtomicBool>,
) {
    let _guard = ActiveClientGuard::enter(Arc::clone(&stats));
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();

    loop {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let resp_line = process_ipc_jsonrpc_line(&kernel, &stats, trimmed);
                if writer.write_all(resp_line.as_bytes()).is_err()
                    || writer.write_all(b"\n").is_err()
                    || writer.flush().is_err()
                {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

fn process_ipc_jsonrpc_line(kernel: &KovaKernel, stats: &IpcStats, raw: &str) -> String {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            }))
            .unwrap_or_default();
        }
    };

    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32600, "message": "Invalid Request: missing method" }
        }))
        .unwrap_or_default();
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    stats.record_request(method, kernel.events());

    match dispatch_agent_method(kernel, method, params, "desktop-host", Some(stats)) {
        Ok(result) => serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }))
        .unwrap_or_default(),
        Err(err) => {
            let code = match &err {
                KernelError::InvalidInput(_) => -32602,
                KernelError::NotFound(_) => -32004,
                _ => -32000,
            };
            let code = if err.to_string().contains("unknown IPC method") {
                -32601
            } else {
                code
            };
            serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": err.to_string() }
            }))
            .unwrap_or_default()
        }
    }
}

// ============================================================================
// Cross-Platform Local IPC Client
// ============================================================================

pub struct IpcClient {
    endpoint: String,
    next_id: u64,
    #[cfg(unix)]
    reader: BufReader<std::os::unix::net::UnixStream>,
    #[cfg(unix)]
    writer: std::os::unix::net::UnixStream,
    #[cfg(windows)]
    reader: BufReader<std::fs::File>,
    #[cfg(windows)]
    writer: std::fs::File,
}

impl IpcClient {
    /// Connects to a running local Kova desktop host IPC server within `timeout_ms`.
    #[cfg(unix)]
    pub fn connect(endpoint: &str, timeout_ms: u64) -> KernelResult<Self> {
        use std::os::unix::net::UnixStream;

        let path = Path::new(endpoint);
        if !path.exists() {
            return Err(KernelError::NotFound(format!(
                "IPC endpoint not found: {endpoint}"
            )));
        }

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50));
        let stream = loop {
            match UnixStream::connect(path) {
                Ok(s) => break s,
                Err(e) if Instant::now() < deadline && e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => return Err(KernelError::Io(e)),
            }
        };

        let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let writer = stream.try_clone()?;
        let reader = BufReader::new(stream);

        Ok(Self {
            endpoint: endpoint.to_string(),
            next_id: 1,
            reader,
            writer,
        })
    }

    #[cfg(windows)]
    pub fn connect(endpoint: &str, timeout_ms: u64) -> KernelResult<Self> {
        use std::fs::OpenOptions;

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50));
        let file = loop {
            match OpenOptions::new().read(true).write(true).open(endpoint) {
                Ok(f) => break f,
                Err(e) if e.raw_os_error() == Some(231) && Instant::now() < deadline => {
                    // ERROR_PIPE_BUSY: wait briefly and retry
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => return Err(KernelError::Io(e)),
            }
        };
        let writer = file.try_clone()?;
        let reader = BufReader::new(file);

        Ok(Self {
            endpoint: endpoint.to_string(),
            next_id: 1,
            reader,
            writer,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn call(&mut self, method: &str, params: Value) -> KernelResult<Value> {
        let id = self.next_id;
        self.next_id += 1;

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let encoded = serde_json::to_string(&payload)
            .map_err(|e| KernelError::Internal(format!("IPC 序列化失败: {e}")))?;

        self.writer.write_all(encoded.as_bytes())?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()?;

        let mut line = String::new();
        let n = self.reader.read_line(&mut line)?;
        if n == 0 {
            return Err(KernelError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "IPC host closed connection",
            )));
        }

        let resp: Value = serde_json::from_str(line.trim())
            .map_err(|e| KernelError::Internal(format!("IPC 响应解析失败: {e}")))?;

        if let Some(err) = resp.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("IPC error")
                .to_string();
            let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32000);
            return Err(match code {
                -32602 => KernelError::InvalidInput(msg),
                -32004 => KernelError::NotFound(msg),
                _ => KernelError::Execution(msg),
            });
        }

        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    pub fn ping(&mut self) -> KernelResult<Value> {
        self.call("ping", json!({}))
    }
}

// ============================================================================
// Shared High-Density Token-Bounded Agent / IPC Method Dispatcher
// ============================================================================

/// Executes any of the shared IPC / MCP methods against a live `KovaKernel`.
/// Used identically by:
/// - `IpcServer` inside Kova Desktop (`mode = "desktop-host"`), and
/// - `kova-mcp` standalone fallback when Desktop is not running (`mode = "standalone"`).
pub fn dispatch_agent_method(
    kernel: &KovaKernel,
    method: &str,
    params: Value,
    mode: &str,
    stats: Option<&IpcStats>,
) -> KernelResult<Value> {
    match method {
        "ping" => Ok(handle_ping(kernel, mode, stats)),
        "workspace_overview" => handle_workspace_overview(kernel, &params, mode),
        "diagnostics_errors" => handle_diagnostics_errors(kernel, &params, mode),
        "file_preview" => handle_file_preview(kernel, &params),
        "git_context" => handle_git_context(&params),
        "doc_diff" => handle_doc_diff(&params),
        "doc_convert" => handle_doc_convert(kernel, &params),
        "service_manage" => handle_service_manage(kernel, &params, mode),
        "terminal_snapshot" => handle_terminal_snapshot(kernel, &params, mode),
        "hardware_serial" => handle_hardware_serial(kernel, &params, mode),
        other => Err(KernelError::InvalidInput(format!(
            "unknown IPC method: {other}"
        ))),
    }
}

fn param_str<'a>(params: &'a Value, snake: &str, camel: &str) -> Option<&'a str> {
    params
        .get(snake)
        .or_else(|| params.get(camel))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn param_usize(params: &Value, snake: &str, camel: &str) -> Option<usize> {
    params
        .get(snake)
        .or_else(|| params.get(camel))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
}

fn param_u64(params: &Value, snake: &str, camel: &str) -> Option<u64> {
    params
        .get(snake)
        .or_else(|| params.get(camel))
        .and_then(Value::as_u64)
}

fn param_bool(params: &Value, snake: &str, camel: &str) -> Option<bool> {
    params
        .get(snake)
        .or_else(|| params.get(camel))
        .and_then(Value::as_bool)
}

fn handle_ping(kernel: &KovaKernel, mode: &str, stats: Option<&IpcStats>) -> Value {
    let endpoint = default_ipc_endpoint(&kernel.paths().home_dir);
    json!({
        "ok": true,
        "mode": mode,
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "os": platform::current_os(),
        "arch": platform::current_arch(),
        "homeDir": kernel.paths().home_dir.to_string_lossy(),
        "endpoint": endpoint,
        "totalRequests": stats.map(|s| s.total_requests.load(Ordering::Relaxed)).unwrap_or(0),
        "activeClients": stats.map(|s| s.active_clients.load(Ordering::Relaxed)).unwrap_or(0),
    })
}

/// Resolves an optional `project_path` to `(optional_registered_project_id, project_root_path, display_name)`.
fn resolve_target_project(
    kernel: &KovaKernel,
    project_path: Option<&str>,
) -> KernelResult<Option<(Option<String>, PathBuf, String)>> {
    let recents = kernel.list_recent_projects().unwrap_or_default();

    if let Some(raw) = project_path {
        let p = PathBuf::from(raw);
        if !p.is_dir() {
            return Err(KernelError::NotFound(format!("项目目录不存在：{raw}")));
        }
        let canon = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        let matched = recents.iter().find(|r| {
            let rp = Path::new(&r.root_path);
            std::fs::canonicalize(rp)
                .map(|c| c == canon)
                .unwrap_or_else(|_| rp == p)
        });
        let name = matched
            .map(|m| m.name.clone())
            .or_else(|| canon.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| raw.to_string());
        return Ok(Some((matched.map(|m| m.id.clone()), canon, name)));
    }

    // No explicit project_path: prefer currently active project in Desktop host, then latest recent
    if let Some(active_id) = kernel.active_project_id() {
        if let Some(rec) = recents.iter().find(|r| r.id == active_id) {
            let p = PathBuf::from(&rec.root_path);
            if p.is_dir() {
                return Ok(Some((Some(rec.id.clone()), p, rec.name.clone())));
            }
        }
    }

    for rec in recents {
        let p = PathBuf::from(&rec.root_path);
        if p.is_dir() {
            return Ok(Some((Some(rec.id), p, rec.name)));
        }
    }

    Ok(None)
}

fn detect_project_dna(root: &Path) -> Vec<String> {
    let mut tags = Vec::new();
    let checks: &[(&str, &str)] = &[
        (".git", "git"),
        ("Cargo.toml", "rust"),
        ("package.json", "node"),
        ("tsconfig.json", "typescript"),
        ("pyproject.toml", "python"),
        ("requirements.txt", "python"),
        ("go.mod", "go"),
        ("pom.xml", "java-maven"),
        ("build.gradle", "java-gradle"),
        ("build.gradle.kts", "java-gradle"),
        ("Dockerfile", "docker"),
        ("compose.yaml", "docker-compose"),
        ("docker-compose.yml", "docker-compose"),
        ("platformio.ini", "hardware-platformio"),
        ("sdkconfig", "hardware-espidf"),
        ("Embed.toml", "hardware-probe-rs"),
        ("CMakeLists.txt", "cmake"),
        ("Makefile", "make"),
        ("src-tauri", "tauri"),
    ];
    for (marker, tag) in checks {
        if root.join(marker).exists() && !tags.iter().any(|t| t == tag) {
            tags.push((*tag).to_string());
        }
    }
    if let Ok(rd) = std::fs::read_dir(root) {
        for entry in rd.flatten().take(120) {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".ioc") && !tags.iter().any(|t| t == "stm32-cubemx") {
                tags.push("stm32-cubemx".into());
            } else if (name.ends_with(".kicad_pro") || name.ends_with(".kicad_pcb"))
                && !tags.iter().any(|t| t == "kicad")
            {
                tags.push("kicad".into());
            } else if (name.ends_with(".docx") || name.ends_with(".xlsx") || name.ends_with(".pdf"))
                && !tags.iter().any(|t| t == "office-docs")
            {
                tags.push("office-docs".into());
            }
        }
    }
    tags
}

fn run_git_readonly(root: &Path, args: &[&str]) -> KernelResult<String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(root)
        .env("PATH", platform::resolved_user_path())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_command_for_process_tree(&mut cmd);

    let out = cmd
        .output()
        .map_err(|e| KernelError::Execution(format!("调用 git 失败：{e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(KernelError::Execution(if stderr.is_empty() {
            format!("git {} 失败（退出码 {:?}）", args.join(" "), out.status.code())
        } else {
            stderr
        }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Debug, Default)]
struct GitStatusSummary {
    is_repo: bool,
    branch: Option<String>,
    head_oid: Option<String>,
    detached: bool,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    staged: Vec<Value>,
    unstaged: Vec<Value>,
    untracked: Vec<Value>,
    conflicted: Vec<Value>,
    total_additions: u64,
    total_deletions: u64,
}

fn parse_git_numstat(raw: &str) -> HashMap<String, (u64, u64, bool)> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let binary = parts[0].trim() == "-" || parts[1].trim() == "-";
        let add = if binary {
            0
        } else {
            parts[0].trim().parse::<u64>().unwrap_or(0)
        };
        let del = if binary {
            0
        } else {
            parts[1].trim().parse::<u64>().unwrap_or(0)
        };
        let path = parts[2..].join("\t").trim().to_string();
        map.insert(path, (add, del, binary));
    }
    map
}

fn collect_git_status_summary(root: &Path) -> GitStatusSummary {
    let inside = run_git_readonly(root, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s.trim() == "true")
        .unwrap_or(false);
    if !inside {
        return GitStatusSummary::default();
    }

    let mut summary = GitStatusSummary {
        is_repo: true,
        ..Default::default()
    };

    let status_out =
        run_git_readonly(root, &["status", "--porcelain=v2", "--branch"]).unwrap_or_default();
    let staged_stats = run_git_readonly(root, &["diff", "--cached", "--numstat"])
        .map(|s| parse_git_numstat(&s))
        .unwrap_or_default();
    let unstaged_stats = run_git_readonly(root, &["diff", "--numstat"])
        .map(|s| parse_git_numstat(&s))
        .unwrap_or_default();

    for line in status_out.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            let v = rest.trim();
            summary.head_oid = if v == "(initial)" {
                None
            } else {
                Some(v.chars().take(12).collect())
            };
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            let v = rest.trim();
            if v == "(detached)" {
                summary.detached = true;
            } else {
                summary.branch = Some(v.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            summary.upstream = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() >= 2 {
                summary.ahead = parts[0].trim_start_matches('+').parse().unwrap_or(0);
                summary.behind = parts[1].trim_start_matches('-').parse().unwrap_or(0);
            }
        } else if let Some(path) = line.strip_prefix("? ") {
            summary.untracked.push(json!({
                "path": path,
                "status": "?",
            }));
        } else if line.starts_with("u ") {
            let parts: Vec<&str> = line.splitn(11, ' ').collect();
            if let Some(path) = parts.last() {
                summary.conflicted.push(json!({
                    "path": *path,
                    "status": "U",
                }));
            }
        } else if line.starts_with("1 ") {
            let parts: Vec<&str> = line.splitn(9, ' ').collect();
            if parts.len() == 9 {
                let xy = parts[1].as_bytes();
                let path = parts[8];
                if xy.len() >= 2 {
                    if xy[0] != b'.' {
                        let (a, d, b) = staged_stats.get(path).copied().unwrap_or((0, 0, false));
                        summary.total_additions += a;
                        summary.total_deletions += d;
                        summary.staged.push(json!({
                            "path": path,
                            "status": (xy[0] as char).to_string(),
                            "additions": a,
                            "deletions": d,
                            "binary": b,
                        }));
                    }
                    if xy[1] != b'.' {
                        let (a, d, b) = unstaged_stats.get(path).copied().unwrap_or((0, 0, false));
                        summary.total_additions += a;
                        summary.total_deletions += d;
                        summary.unstaged.push(json!({
                            "path": path,
                            "status": (xy[1] as char).to_string(),
                            "additions": a,
                            "deletions": d,
                            "binary": b,
                        }));
                    }
                }
            }
        } else if line.starts_with("2 ") {
            let left = line.split('\t').next().unwrap_or(line);
            let parts: Vec<&str> = left.splitn(10, ' ').collect();
            if parts.len() == 10 {
                let xy = parts[1].as_bytes();
                let path = parts[9];
                if xy.len() >= 2 && xy[0] != b'.' {
                    let (a, d, b) = staged_stats.get(path).copied().unwrap_or((0, 0, false));
                    summary.total_additions += a;
                    summary.total_deletions += d;
                    summary.staged.push(json!({
                        "path": path,
                        "status": (xy[0] as char).to_string(),
                        "additions": a,
                        "deletions": d,
                        "binary": b,
                    }));
                }
                if xy.len() >= 2 && xy[1] != b'.' {
                    let (a, d, b) = unstaged_stats.get(path).copied().unwrap_or((0, 0, false));
                    summary.total_additions += a;
                    summary.total_deletions += d;
                    summary.unstaged.push(json!({
                        "path": path,
                        "status": (xy[1] as char).to_string(),
                        "additions": a,
                        "deletions": d,
                        "binary": b,
                    }));
                }
            }
        }
    }

    summary
}

// ---- Tool 1: kova_workspace_overview (<= 8 KiB) ----

fn handle_workspace_overview(kernel: &KovaKernel, params: &Value, mode: &str) -> KernelResult<Value> {
    let project_path = param_str(params, "project_path", "projectPath");
    let resolved = resolve_target_project(kernel, project_path)?;

    let serial_ports = kernel.list_serial_ports();
    let open_serial = kernel.serial_list_open();
    let pty_sessions = kernel.pty_list();

    let result = if let Some((proj_id, root, name)) = resolved {
        let overview = kfs::summarize_project(&root)?;
        let dna = detect_project_dna(&root);
        let top_entries: Vec<String> = overview
            .entries
            .iter()
            .take(40)
            .map(|e| {
                if e.is_dir {
                    format!("{}/", e.name)
                } else {
                    e.name.clone()
                }
            })
            .collect();

        let git_sum = collect_git_status_summary(&root);
        let git_total_changes = git_sum.staged.len()
            + git_sum.unstaged.len()
            + git_sum.untracked.len()
            + git_sum.conflicted.len();

        let svc_key = proj_id
            .clone()
            .unwrap_or_else(|| format!("path:{}", root.display()));
        let services = kernel.services().list(&svc_key, &root);
        let running_count = services
            .iter()
            .filter(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting))
            .count();
        let failed_count = services
            .iter()
            .filter(|s| s.status == ServiceStatus::Failed)
            .count();
        let compact_services: Vec<Value> = services
            .iter()
            .take(20)
            .map(|s| {
                json!({
                    "id": s.definition.id,
                    "name": s.definition.name,
                    "kind": s.definition.kind,
                    "status": s.status,
                    "health": s.health,
                    "ports": s.definition.ports,
                })
            })
            .collect();

        let diag_sum = kernel.diagnostics_summary(proj_id.as_deref());

        json!({
            "mode": mode,
            "os": platform::current_os(),
            "arch": platform::current_arch(),
            "project": {
                "id": proj_id,
                "name": name,
                "rootPath": root.to_string_lossy(),
                "dna": dna,
                "totalTopEntries": overview.total_top_entries,
            },
            "topEntries": top_entries,
            "git": {
                "isRepo": git_sum.is_repo,
                "branch": git_sum.branch,
                "headOid": git_sum.head_oid,
                "detached": git_sum.detached,
                "ahead": git_sum.ahead,
                "behind": git_sum.behind,
                "stagedCount": git_sum.staged.len(),
                "unstagedCount": git_sum.unstaged.len(),
                "untrackedCount": git_sum.untracked.len(),
                "conflictedCount": git_sum.conflicted.len(),
                "totalChanges": git_total_changes,
            },
            "services": {
                "total": services.len(),
                "running": running_count,
                "failed": failed_count,
                "items": compact_services,
            },
            "diagnostics": diag_sum,
            "terminals": {
                "activeCount": pty_sessions.iter().filter(|s| s.alive).count(),
                "totalCount": pty_sessions.len(),
            },
            "serial": {
                "availablePorts": serial_ports.len(),
                "openPorts": open_serial.iter().map(|s| s.port_name.clone()).collect::<Vec<_>>(),
            },
            "truncated": false,
        })
    } else {
        let diag_sum = kernel.diagnostics_summary(None);
        let running_svcs = kernel.services().list_all_managed();
        json!({
            "mode": mode,
            "os": platform::current_os(),
            "arch": platform::current_arch(),
            "project": Value::Null,
            "note": "未指定 project_path 且暂无已打开项目；可传入 project_path 查询指定目录，或使用工具箱/文件预览工具。",
            "services": {
                "total": running_svcs.len(),
                "running": running_svcs.iter().filter(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting)).count(),
            },
            "diagnostics": diag_sum,
            "terminals": {
                "activeCount": pty_sessions.iter().filter(|s| s.alive).count(),
                "totalCount": pty_sessions.len(),
            },
            "serial": {
                "availablePorts": serial_ports.len(),
                "openPorts": open_serial.iter().map(|s| s.port_name.clone()).collect::<Vec<_>>(),
            },
            "truncated": false,
        })
    };

    Ok(enforce_json_byte_budget(result, BUDGET_WORKSPACE_OVERVIEW))
}

// ---- Tool 2: kova_diagnostics_errors (<= 16 KiB) ----

fn handle_diagnostics_errors(
    kernel: &KovaKernel,
    params: &Value,
    mode: &str,
) -> KernelResult<Value> {
    let project_path = param_str(params, "project_path", "projectPath");
    let source = param_str(params, "source", "source");
    let severity_raw = param_str(params, "severity", "severity");
    let limit = param_usize(params, "limit", "limit")
        .unwrap_or(30)
        .clamp(1, 100);

    let severity = match severity_raw.map(|s| s.to_lowercase()).as_deref() {
        Some("error") => Some(DiagnosticSeverity::Error),
        Some("warning") | Some("warn") => Some(DiagnosticSeverity::Warning),
        Some("all") | None => None,
        Some(other) => {
            return Err(KernelError::InvalidInput(format!(
                "无效的 severity 参数 '{other}'，可选值：error, warning, all"
            )));
        }
    };

    let project_id = if let Some(raw) = project_path {
        resolve_target_project(kernel, Some(raw))?.and_then(|(id, _, _)| id)
    } else {
        None
    };

    let mut items = kernel.list_diagnostics(project_id.as_deref(), source, severity, limit);
    let mut summary = kernel.diagnostics_summary(project_id.as_deref());
    let mut from_history = false;

    // In standalone mode, if live memory store is empty, extract historical errors from SQLite task_runs
    if mode == "standalone" && items.is_empty() {
        if let Ok(runs) = kernel.list_task_runs(project_id.as_deref(), 25) {
            let temp_store = DiagnosticsStore::new(EventBus::new(16));
            for run in runs {
                if !run.output_tail.trim().is_empty() {
                    temp_store.ingest_text(
                        run.project_id.as_deref(),
                        "task",
                        run.module_id.as_deref(),
                        &run.output_tail,
                    );
                }
            }
            let hist_items = temp_store.list(project_id.as_deref(), source, severity, limit);
            if !hist_items.is_empty() {
                summary = temp_store.summary(project_id.as_deref());
                items = hist_items;
                from_history = true;
            }
        }
    }

    let compact_errors: Vec<Value> = items
        .into_iter()
        .map(|d| {
            let clean_msg = strip_ansi(&d.message);
            let clean_snip = strip_ansi(&d.raw_snippet);
            let five_lines: String = clean_snip
                .lines()
                .take(5)
                .collect::<Vec<_>>()
                .join("\n");
            let (bounded_snip, _) = truncate_utf8_bytes(&five_lines, 512);
            json!({
                "id": d.id,
                "source": d.source,
                "serviceId": d.service_id,
                "severity": d.severity,
                "filePath": d.file_path,
                "line": d.line,
                "col": d.col,
                "message": clean_msg,
                "count": d.count,
                "snippet": bounded_snip,
                "lastSeen": d.last_seen,
            })
        })
        .collect();

    let resp = json!({
        "mode": mode,
        "fromHistory": from_history,
        "summary": summary,
        "returned": compact_errors.len(),
        "errors": compact_errors,
        "truncated": false,
    });

    Ok(enforce_json_byte_budget(resp, BUDGET_DIAGNOSTICS_ERRORS))
}

// ---- Tool 3: kova_file_preview (<= 24 KiB) ----

fn slice_lines_1based(text: &str, start_line: usize, max_lines: usize) -> (String, usize, usize, bool, Option<usize>) {
    let start = start_line.max(1);
    let cap = max_lines.clamp(1, 2000);
    let all_lines: Vec<&str> = text.lines().collect();
    let total = all_lines.len();
    if total == 0 || start > total {
        return (String::new(), 0, total, false, None);
    }
    let slice_start = start - 1;
    let slice_end = (slice_start + cap).min(total);
    let joined = all_lines[slice_start..slice_end].join("\n");
    let truncated = slice_end < total;
    let next_start = if truncated { Some(slice_end + 1) } else { None };
    (joined, slice_end - slice_start, total, truncated, next_start)
}

fn format_markdown_table(columns: &[String], rows: &[Vec<String>], max_rows: usize) -> String {
    if columns.is_empty() && rows.is_empty() {
        return String::new();
    }
    let header_cols: Vec<String> = if !columns.is_empty() {
        columns.to_vec()
    } else if let Some(first) = rows.first() {
        (0..first.len()).map(|i| format!("Col{}", i + 1)).collect()
    } else {
        return String::new();
    };

    let esc = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut md = String::new();
    md.push_str("| ");
    md.push_str(&header_cols.iter().map(|c| esc(c)).collect::<Vec<_>>().join(" | "));
    md.push_str(" |\n| ");
    md.push_str(&header_cols.iter().map(|_| "---").collect::<Vec<_>>().join(" | "));
    md.push_str(" |\n");

    for row in rows.iter().take(max_rows) {
        md.push_str("| ");
        let mut cells = Vec::with_capacity(header_cols.len());
        for i in 0..header_cols.len() {
            cells.push(esc(row.get(i).map(String::as_str).unwrap_or("")));
        }
        md.push_str(&cells.join(" | "));
        md.push_str(" |\n");
    }
    md
}

fn handle_file_preview(kernel: &KovaKernel, params: &Value) -> KernelResult<Value> {
    let raw_path = param_str(params, "path", "path")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 path".into()))?;
    let project_path = param_str(params, "project_path", "projectPath");
    let start_line = param_usize(params, "start_line", "startLine").unwrap_or(1).max(1);
    let max_lines = param_usize(params, "max_lines", "maxLines")
        .unwrap_or(200)
        .clamp(1, 2000);
    let view_mode = param_str(params, "mode", "mode")
        .unwrap_or("auto")
        .to_lowercase();

    let resolved_path: PathBuf = if let Some(proj) = project_path {
        let root = Path::new(proj);
        if !root.is_dir() {
            return Err(KernelError::NotFound(format!("项目目录不存在：{proj}")));
        }
        kfs::resolve_project_path(root, raw_path)?
    } else {
        let p = Path::new(raw_path);
        if p.is_absolute() {
            p.to_path_buf()
        } else if let Ok(Some((_, root, _))) = resolve_target_project(kernel, None) {
            kfs::resolve_project_path(&root, raw_path)?
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(p)
        }
    };

    if !resolved_path.is_file() {
        return Err(KernelError::NotFound(format!(
            "文件不存在：{}",
            resolved_path.display()
        )));
    }

    let preview_resp = kernel.preview_file(
        ExecutionScope::Global { cwd: None },
        &resolved_path.to_string_lossy(),
        PreviewOptions {
            start_line: Some(start_line),
            line_count: Some(max_lines),
            max_rows: Some(150),
            ..Default::default()
        },
    )?;

    let mut out = match preview_resp.payload {
        PreviewPayload::Code {
            language,
            text,
            start_line: sl,
            line_count,
            total_lines,
            truncated,
            encoding,
            ..
        } => {
            let next_start = if truncated { Some(sl + line_count) } else { None };
            json!({
                "kind": "code",
                "language": language,
                "encoding": encoding,
                "startLine": sl,
                "lineCount": line_count,
                "totalLines": total_lines,
                "nextStartLine": next_start,
                "truncated": truncated,
                "content": text,
            })
        }
        PreviewPayload::StructuredData {
            format,
            raw_text,
            parsed_json,
            table_preview,
            parse_error,
            truncated: raw_trunc,
        } => {
            if view_mode == "structured" {
                json!({
                    "kind": "structuredData",
                    "format": format,
                    "parseError": parse_error,
                    "parsedJson": parsed_json,
                    "truncated": raw_trunc,
                })
            } else if view_mode == "auto" && matches!(format.as_str(), "csv" | "tsv") {
                let md = table_preview
                    .as_ref()
                    .map(|s| format_markdown_table(&s.columns, &s.rows, max_lines))
                    .unwrap_or_else(|| raw_text.clone());
                let (sliced, count, total, trunc, next) = slice_lines_1based(&md, start_line, max_lines);
                json!({
                    "kind": "structuredData",
                    "format": format,
                    "startLine": start_line,
                    "lineCount": count,
                    "totalLines": total,
                    "nextStartLine": next,
                    "truncated": trunc || raw_trunc,
                    "content": sliced,
                })
            } else {
                let (sliced, count, total, trunc, next) =
                    slice_lines_1based(&raw_text, start_line, max_lines);
                json!({
                    "kind": "structuredData",
                    "format": format,
                    "parseError": parse_error,
                    "startLine": start_line,
                    "lineCount": count,
                    "totalLines": total,
                    "nextStartLine": next,
                    "truncated": trunc || raw_trunc,
                    "content": sliced,
                })
            }
        }
        PreviewPayload::Markdown {
            format,
            raw_text,
            headings,
            truncated: raw_trunc,
            ..
        } => {
            let (sliced, count, total, trunc, next) =
                slice_lines_1based(&raw_text, start_line, max_lines);
            let compact_headings: Vec<String> = headings
                .iter()
                .take(40)
                .map(|h| format!("{} {}", "#".repeat(h.level.max(1) as usize), h.text))
                .collect();
            json!({
                "kind": "markdown",
                "format": format,
                "headings": compact_headings,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc || raw_trunc,
                "content": sliced,
            })
        }
        PreviewPayload::HtmlSandbox {
            raw_html,
            truncated: raw_trunc,
            ..
        } => {
            let (sliced, count, total, trunc, next) =
                slice_lines_1based(&raw_html, start_line, max_lines);
            json!({
                "kind": "html",
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc || raw_trunc,
                "content": sliced,
            })
        }
        PreviewPayload::Pdf {
            page_count,
            extracted_text,
            text_extract_available,
            ..
        } => {
            let text = extracted_text.unwrap_or_default();
            let (sliced, count, total, trunc, next) =
                slice_lines_1based(&text, start_line, max_lines);
            json!({
                "kind": "pdf",
                "pageCount": page_count,
                "textExtractAvailable": text_extract_available,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc,
                "content": sliced,
            })
        }
        PreviewPayload::OfficeDocument {
            format,
            markdown_text,
            plain_text,
            headings,
            metadata,
            warnings,
            ..
        } => {
            let body = if !markdown_text.trim().is_empty() && view_mode != "text" {
                markdown_text
            } else {
                plain_text
            };
            let (sliced, count, total, trunc, next) =
                slice_lines_1based(&body, start_line, max_lines);
            json!({
                "kind": "officeDocument",
                "format": format,
                "metadata": metadata,
                "headingCount": headings.len(),
                "warnings": warnings,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc,
                "content": sliced,
            })
        }
        PreviewPayload::Spreadsheet { format, sheets } => {
            let mut md = String::new();
            let mut sheet_names = Vec::new();
            for s in &sheets {
                sheet_names.push(format!("{} ({} rows)", s.name, s.total_rows));
                md.push_str(&format!("## Sheet: {} ({} rows)\n\n", s.name, s.total_rows));
                md.push_str(&format_markdown_table(&s.columns, &s.rows, 120));
                md.push('\n');
            }
            let (sliced, count, total, trunc, next) = slice_lines_1based(&md, start_line, max_lines);
            json!({
                "kind": "spreadsheet",
                "format": format,
                "sheets": sheet_names,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc || sheets.iter().any(|s| s.truncated),
                "content": sliced,
            })
        }
        PreviewPayload::Presentation {
            format,
            slides,
            warnings,
            ..
        } => {
            let mut md = String::new();
            for sl in &slides {
                md.push_str(&format!("## Slide {}: {}\n", sl.index, sl.title));
                for t in &sl.texts {
                    md.push_str(&format!("- {t}\n"));
                }
                md.push('\n');
            }
            let (sliced, count, total, trunc, next) = slice_lines_1based(&md, start_line, max_lines);
            json!({
                "kind": "presentation",
                "format": format,
                "slideCount": slides.len(),
                "warnings": warnings,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc,
                "content": sliced,
            })
        }
        PreviewPayload::ElfSummary {
            arch,
            endian,
            bits,
            elf_type,
            entry_point,
            sections,
            flash_bytes,
            ram_bytes,
            top_symbols,
        } => {
            let mut md = format!(
                "# ELF Summary ({arch} {bits}-bit {endian}, {elf_type})\n- Entry: `{entry_point}`\n- Flash: `{flash_bytes}` bytes\n- RAM: `{ram_bytes}` bytes\n\n## Sections\n"
            );
            let sec_rows: Vec<Vec<String>> = sections
                .iter()
                .take(40)
                .map(|s| vec![s.name.clone(), s.region.clone(), s.address.clone(), s.size.to_string(), s.flags.clone()])
                .collect();
            md.push_str(&format_markdown_table(
                &["Name".into(), "Region".into(), "Addr".into(), "Size".into(), "Flags".into()],
                &sec_rows,
                40,
            ));
            if !top_symbols.is_empty() {
                md.push_str("\n## Top Symbols\n");
                let sym_rows: Vec<Vec<String>> = top_symbols
                    .iter()
                    .take(30)
                    .map(|s| vec![s.name.clone(), s.kind.clone(), s.size.to_string(), s.address.clone()])
                    .collect();
                md.push_str(&format_markdown_table(
                    &["Symbol".into(), "Kind".into(), "Size".into(), "Addr".into()],
                    &sym_rows,
                    30,
                ));
            }
            json!({
                "kind": "elfSummary",
                "arch": arch,
                "bits": bits,
                "endian": endian,
                "flashBytes": flash_bytes,
                "ramBytes": ram_bytes,
                "content": md,
                "truncated": false,
            })
        }
        PreviewPayload::Stm32Ioc {
            mcu_name,
            mcu_family,
            project_name,
            pins,
            peripherals,
            ..
        } => {
            let pin_rows: Vec<Vec<String>> = pins
                .iter()
                .take(80)
                .map(|p| vec![p.pin.clone(), p.signal.clone(), p.mode.clone(), p.label.clone()])
                .collect();
            let mut md = format!(
                "# STM32 CubeMX: {project_name}\n- MCU: `{mcu_name}` ({mcu_family})\n- Peripherals: {}\n\n## Pins\n",
                peripherals.join(", ")
            );
            md.push_str(&format_markdown_table(
                &["Pin".into(), "Signal".into(), "Mode".into(), "Label".into()],
                &pin_rows,
                80,
            ));
            json!({
                "kind": "stm32Ioc",
                "mcuName": mcu_name,
                "mcuFamily": mcu_family,
                "peripherals": peripherals,
                "pinCount": pins.len(),
                "content": md,
                "truncated": pins.len() > 80,
            })
        }
        PreviewPayload::SqliteSummary {
            tables,
            active_table,
            columns,
            rows,
            total_rows,
            offset,
            truncated,
        } => {
            let md = format_markdown_table(&columns, &rows, 80);
            json!({
                "kind": "sqliteSummary",
                "tables": tables,
                "activeTable": active_table,
                "totalRows": total_rows,
                "offset": offset,
                "content": md,
                "truncated": truncated,
            })
        }
        PreviewPayload::ArchiveTree {
            format,
            total_entries,
            total_uncompressed,
            total_compressed,
            entries,
            truncated,
        } => {
            let compact: Vec<String> = entries
                .iter()
                .take(120)
                .map(|e| {
                    if e.is_dir {
                        format!("{}/", e.path.trim_end_matches('/'))
                    } else {
                        format!("{} ({} B)", e.path, e.uncompressed_size)
                    }
                })
                .collect();
            json!({
                "kind": "archiveTree",
                "format": format,
                "totalEntries": total_entries,
                "totalCompressed": total_compressed,
                "totalUncompressed": total_uncompressed,
                "entries": compact,
                "truncated": truncated || entries.len() > 120,
            })
        }
        PreviewPayload::HexDump {
            format,
            offset,
            length,
            total_bytes,
            lines,
            summary,
        } => {
            let text = lines
                .iter()
                .take(64)
                .map(|l| format!("{}  {}  |{}|", l.address, l.hex_bytes, l.ascii))
                .collect::<Vec<_>>()
                .join("\n");
            json!({
                "kind": "hexDump",
                "format": format,
                "offset": offset,
                "length": length,
                "totalBytes": total_bytes,
                "summary": summary,
                "content": text,
                "truncated": total_bytes > (offset + length as u64),
            })
        }
        PreviewPayload::Image {
            width,
            height,
            mime,
            byte_size,
            raw_svg,
            ..
        } => json!({
            "kind": "image",
            "mime": mime,
            "width": width,
            "height": height,
            "byteSize": byte_size,
            "content": raw_svg.unwrap_or_default(),
            "truncated": false,
        }),
        PreviewPayload::HardwareCad {
            format,
            summary,
            layers,
            metadata,
            raw_text,
            truncated: raw_trunc,
            ..
        } => {
            let (sliced, count, total, trunc, next) =
                slice_lines_1based(&raw_text, start_line, max_lines);
            json!({
                "kind": "hardwareCad",
                "format": format,
                "summary": summary,
                "layers": layers,
                "metadata": metadata,
                "startLine": start_line,
                "lineCount": count,
                "totalLines": total,
                "nextStartLine": next,
                "truncated": trunc || raw_trunc,
                "content": sliced,
            })
        }
        PreviewPayload::UnsupportedSpecial {
            reason,
            mime_guess,
            byte_size,
            sha256_prefix,
            hex_head,
        } => json!({
            "kind": "unsupportedSpecial",
            "reason": reason,
            "mimeGuess": mime_guess,
            "byteSize": byte_size,
            "sha256Prefix": sha256_prefix,
            "hexHead": hex_head,
            "truncated": false,
        }),
    };

    if let Some(obj) = out.as_object_mut() {
        obj.insert("path".into(), Value::String(preview_resp.path));
        obj.insert("fileName".into(), Value::String(preview_resp.file_name));
        obj.insert("byteSize".into(), Value::Number(preview_resp.byte_size.into()));
        obj.insert("mime".into(), Value::String(preview_resp.mime));
    }

    Ok(enforce_json_byte_budget(out, BUDGET_FILE_PREVIEW))
}

// ---- Tool 4: kova_git_context (<= 24 KiB) ----

fn validate_git_ref_arg(arg: &str, label: &str) -> KernelResult<()> {
    let t = arg.trim();
    if t.is_empty() || t.starts_with('-') || t.contains('\0') || t.contains('\n') {
        return Err(KernelError::InvalidInput(format!(
            "非法的 Git {label} 参数：{arg}"
        )));
    }
    Ok(())
}

fn handle_git_context(params: &Value) -> KernelResult<Value> {
    let project_path = param_str(params, "project_path", "projectPath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 project_path".into()))?;
    let mode = param_str(params, "mode", "mode")
        .unwrap_or("summary")
        .to_lowercase();
    let target = param_str(params, "target", "target");
    let file_path = param_str(params, "file_path", "filePath");
    let limit = param_usize(params, "limit", "limit")
        .unwrap_or(15)
        .clamp(1, 50);

    let root = Path::new(project_path);
    if !root.is_dir() {
        return Err(KernelError::NotFound(format!("项目目录不存在：{project_path}")));
    }
    if let Some(fp) = file_path {
        let _ = kfs::resolve_project_path(root, fp)?;
    }

    let inside = run_git_readonly(root, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s.trim() == "true")
        .unwrap_or(false);
    if !inside {
        return Ok(json!({
            "isRepo": false,
            "projectPath": project_path,
            "message": "当前目录不是 Git 仓库",
            "truncated": false,
        }));
    }

    let result = match mode.as_str() {
        "summary" => {
            let status = collect_git_status_summary(root);
            let limit_str = limit.to_string();
            let log_raw = run_git_readonly(
                root,
                &[
                    "log",
                    "-n",
                    &limit_str,
                    "--pretty=format:%H%x1f%h%x1f%P%x1f%an%x1f%cr%x1f%D%x1f%s",
                ],
            )
            .unwrap_or_default();

            let recent_commits: Vec<Value> = log_raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|line| {
                    let parts: Vec<&str> = line.split('\x1f').collect();
                    json!({
                        "hash": parts.first().copied().unwrap_or(""),
                        "shortHash": parts.get(1).copied().unwrap_or(""),
                        "parents": parts.get(2).copied().unwrap_or("").split_whitespace().collect::<Vec<_>>(),
                        "author": parts.get(3).copied().unwrap_or(""),
                        "relativeTime": parts.get(4).copied().unwrap_or(""),
                        "refs": parts.get(5).copied().unwrap_or(""),
                        "subject": parts.get(6).copied().unwrap_or(""),
                    })
                })
                .collect();

            let total_count = status.staged.len()
                + status.unstaged.len()
                + status.untracked.len()
                + status.conflicted.len();

            json!({
                "isRepo": true,
                "mode": "summary",
                "branch": status.branch,
                "headOid": status.head_oid,
                "detached": status.detached,
                "upstream": status.upstream,
                "ahead": status.ahead,
                "behind": status.behind,
                "changes": {
                    "staged": status.staged,
                    "unstaged": status.unstaged,
                    "untracked": status.untracked,
                    "conflicted": status.conflicted,
                    "totalCount": total_count,
                    "totalAdditions": status.total_additions,
                    "totalDeletions": status.total_deletions,
                },
                "recentCommits": recent_commits,
                "truncated": false,
            })
        }
        "diff" => {
            let mut stat = String::new();
            let diff_raw = if let Some(fp) = file_path {
                if let Some(t) = target {
                    validate_git_ref_arg(t, "target")?;
                    run_git_readonly(root, &["diff", "--no-color", t, "--", fp]).unwrap_or_default()
                } else {
                    let unstaged =
                        run_git_readonly(root, &["diff", "--no-color", "--", fp]).unwrap_or_default();
                    let staged =
                        run_git_readonly(root, &["diff", "--no-color", "--cached", "--", fp])
                            .unwrap_or_default();
                    if !staged.is_empty() && !unstaged.is_empty() {
                        format!("# STAGED\n{staged}\n# UNSTAGED\n{unstaged}")
                    } else if !staged.is_empty() {
                        staged
                    } else if !unstaged.is_empty() {
                        unstaged
                    } else {
                        // Possibly untracked file
                        let abs = kfs::resolve_project_path(root, fp)?;
                        if abs.is_file() {
                            let bytes = std::fs::read(&abs).unwrap_or_default();
                            let txt = String::from_utf8_lossy(&bytes[..bytes.len().min(16 * 1024)]);
                            txt.lines()
                                .map(|l| format!("+{l}"))
                                .collect::<Vec<_>>()
                                .join("\n")
                        } else {
                            String::new()
                        }
                    }
                }
            } else if let Some(t) = target {
                validate_git_ref_arg(t, "target")?;
                stat = run_git_readonly(root, &["diff", "--stat", "--no-color", t])
                    .unwrap_or_default();
                run_git_readonly(root, &["diff", "--no-color", t]).unwrap_or_default()
            } else {
                stat = run_git_readonly(root, &["diff", "--stat", "--no-color", "HEAD"])
                    .or_else(|_| run_git_readonly(root, &["diff", "--stat", "--no-color"]))
                    .unwrap_or_default();
                run_git_readonly(root, &["diff", "--no-color", "HEAD"])
                    .or_else(|_| run_git_readonly(root, &["diff", "--no-color"]))
                    .unwrap_or_default()
            };

            json!({
                "isRepo": true,
                "mode": "diff",
                "target": target.unwrap_or("HEAD"),
                "filePath": file_path,
                "stat": strip_ansi(&stat),
                "diff": strip_ansi(&diff_raw),
                "truncated": false,
            })
        }
        "commit" => {
            let rev = target.unwrap_or("HEAD");
            validate_git_ref_arg(rev, "target")?;

            let meta_raw = run_git_readonly(
                root,
                &[
                    "show",
                    "--no-patch",
                    "--pretty=format:%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%b",
                    rev,
                ],
            )?;
            let parts: Vec<&str> = meta_raw.split('\x1f').collect();

            let numstat_raw =
                run_git_readonly(root, &["show", "--numstat", "--format=", rev]).unwrap_or_default();
            let stats = parse_git_numstat(&numstat_raw);
            let mut total_add = 0u64;
            let mut total_del = 0u64;
            let mut files: Vec<Value> = stats
                .into_iter()
                .map(|(p, (a, d, b))| {
                    total_add += a;
                    total_del += d;
                    json!({
                        "path": p,
                        "additions": a,
                        "deletions": d,
                        "binary": b,
                    })
                })
                .collect();
            files.sort_by(|a, b| {
                a["path"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["path"].as_str().unwrap_or(""))
            });

            let diff = file_path.map(|fp| {
                strip_ansi(
                    &run_git_readonly(root, &["show", "--no-color", "--format=", rev, "--", fp])
                        .unwrap_or_default(),
                )
            });

            json!({
                "isRepo": true,
                "mode": "commit",
                "commit": {
                    "hash": parts.first().copied().unwrap_or(""),
                    "shortHash": parts.get(1).copied().unwrap_or(""),
                    "parents": parts.get(2).copied().unwrap_or("").split_whitespace().collect::<Vec<_>>(),
                    "author": parts.get(3).copied().unwrap_or(""),
                    "email": parts.get(4).copied().unwrap_or(""),
                    "dateIso": parts.get(5).copied().unwrap_or(""),
                    "subject": parts.get(6).copied().unwrap_or(""),
                    "body": parts.get(7).copied().unwrap_or("").trim(),
                },
                "files": files,
                "totalAdditions": total_add,
                "totalDeletions": total_del,
                "diff": diff,
                "truncated": false,
            })
        }
        other => {
            return Err(KernelError::InvalidInput(format!(
                "无效的 git_context mode '{other}'，可选值：summary, diff, commit"
            )));
        }
    };

    Ok(enforce_json_byte_budget(result, BUDGET_GIT_CONTEXT))
}

// ---- Tool 5: kova_doc_diff (<= 24 KiB) ----

fn handle_doc_diff(params: &Value) -> KernelResult<Value> {
    let project_path = param_str(params, "project_path", "projectPath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 project_path".into()))?;
    let file_path = param_str(params, "file_path", "filePath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 file_path".into()))?;
    let base_rev = param_str(params, "base_rev", "baseRev").unwrap_or("HEAD");
    let target_rev = param_str(params, "target_rev", "targetRev").unwrap_or("__WORKING__");

    if base_rev != "__WORKING__" && base_rev != "__EMPTY__" {
        validate_git_ref_arg(base_rev, "base_rev")?;
    }
    if target_rev != "__WORKING__" && target_rev != "__EMPTY__" {
        validate_git_ref_arg(target_rev, "target_rev")?;
    }

    let root = Path::new(project_path);
    if !root.is_dir() {
        return Err(KernelError::NotFound(format!("项目目录不存在：{project_path}")));
    }

    let diff = preview::diff_git_file(root, file_path, base_rev, target_rev)?;

    let out = json!({
        "leftLabel": diff.left_label,
        "rightLabel": diff.right_label,
        "mode": diff.mode,
        "fileType": diff.file_type,
        "additions": diff.additions,
        "deletions": diff.deletions,
        "unchanged": diff.unchanged,
        "structuredChanges": diff.structured_changes,
        "unifiedDiff": diff.unified_diff,
        "warnings": diff.warnings,
        "truncated": diff.truncated,
    });

    Ok(enforce_json_byte_budget(out, BUDGET_DOC_DIFF))
}

// ---- Tool 6: kova_doc_convert (<= 8 KiB) ----

fn handle_doc_convert(kernel: &KovaKernel, params: &Value) -> KernelResult<Value> {
    let input_path = param_str(params, "input_path", "inputPath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 input_path".into()))?;
    let output_path = param_str(params, "output_path", "outputPath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 output_path".into()))?;
    let target_format = param_str(params, "target_format", "targetFormat")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 target_format".into()))?;
    let overwrite = param_bool(params, "overwrite", "overwrite").unwrap_or(false);

    let in_p = Path::new(input_path);
    if !in_p.is_file() {
        return Err(KernelError::NotFound(format!("输入文件不存在：{input_path}")));
    }
    let out_p = Path::new(output_path);
    if out_p.exists() && !overwrite {
        return Err(KernelError::InvalidInput(format!(
            "目标文件已存在：{output_path}。若确认覆盖请显式传入 overwrite: true"
        )));
    }

    let started = Instant::now();
    let in_ext = in_p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let norm_target = target_format.trim().trim_start_matches('.').to_lowercase();

    let is_structured_input = matches!(
        in_ext.as_str(),
        "json" | "jsonc" | "yaml" | "yml" | "toml" | "csv" | "tsv" | "sql"
    );
    let is_native_transpile_target = matches!(
        norm_target.as_str(),
        "md" | "markdown" | "docx" | "html" | "htm" | "json" | "yaml" | "yml" | "toml" | "csv"
    );

    let out = if is_structured_input && is_native_transpile_target {
        let res = kernel.transpile_structured(TranspileRequest {
            input_path: Some(input_path.to_string()),
            input_text: None,
            input_format: Some("auto".into()),
            target_format: norm_target.clone(),
            output_path: Some(output_path.to_string()),
            title: None,
            overwrite,
        })?;
        json!({
            "ok": res.ok,
            "engine": "kova-rust-native",
            "inputPath": input_path,
            "detectedInputFormat": res.detected_input_format,
            "targetFormat": res.target_format,
            "outputPath": res.output_path,
            "byteSize": res.byte_size,
            "durationMs": started.elapsed().as_millis() as u64,
            "summary": res.summary,
            "warnings": [],
            "truncated": false,
        })
    } else {
        let res = kernel.convert_document(ConvertRequest {
            input_paths: vec![input_path.to_string()],
            output_dir: None,
            output_path: Some(output_path.to_string()),
            target_format: norm_target.clone(),
            overwrite,
            options: json!({}),
        })?;
        let item = res.items.into_iter().next();
        let (ok, engine, msg, out_actual, size) = match item {
            Some(i) => (i.ok, i.engine, i.message, i.output_path, i.byte_size),
            None => (false, "none".into(), "未产生转换结果".into(), None, None),
        };
        if !ok {
            return Err(KernelError::Execution(msg));
        }
        json!({
            "ok": true,
            "engine": engine,
            "inputPath": input_path,
            "targetFormat": norm_target,
            "outputPath": out_actual,
            "byteSize": size.unwrap_or(0),
            "durationMs": started.elapsed().as_millis() as u64,
            "summary": msg,
            "warnings": [],
            "truncated": false,
        })
    };

    Ok(enforce_json_byte_budget(out, BUDGET_DOC_CONVERT))
}

// ---- Tool 7: kova_service_manage (<= 16 KiB) ----

fn compact_service_info(s: &ServiceInfo) -> Value {
    json!({
        "id": s.definition.id,
        "name": s.definition.name,
        "kind": s.definition.kind,
        "source": s.definition.source,
        "status": s.status,
        "health": s.health,
        "pid": s.pid,
        "ports": s.definition.ports,
        "dependsOn": s.definition.depends_on,
        "lastError": s.last_error,
        "portConflicts": s.port_conflicts,
    })
}

fn handle_service_manage(
    kernel: &KovaKernel,
    params: &Value,
    mode: &str,
) -> KernelResult<Value> {
    let project_path = param_str(params, "project_path", "projectPath")
        .ok_or_else(|| KernelError::InvalidInput("缺少必填参数 project_path".into()))?;
    let action = param_str(params, "action", "action")
        .unwrap_or("list")
        .to_lowercase();
    let service_id = param_str(params, "service_id", "serviceId");
    let tail_lines = param_usize(params, "tail_lines", "tailLines")
        .unwrap_or(80)
        .clamp(1, 500);

    let Some((reg_id, root, _)) = resolve_target_project(kernel, Some(project_path))? else {
        return Err(KernelError::NotFound(format!("项目目录不存在：{project_path}")));
    };
    let project_key = reg_id.unwrap_or_else(|| format!("path:{}", root.display()));

    let out = match action.as_str() {
        "list" => {
            let list = kernel.services().list(&project_key, &root);
            json!({
                "mode": mode,
                "action": "list",
                "projectPath": root.to_string_lossy(),
                "total": list.len(),
                "services": list.iter().map(compact_service_info).collect::<Vec<_>>(),
                "truncated": false,
            })
        }
        "start" => {
            let sid = service_id
                .ok_or_else(|| KernelError::InvalidInput("action=start 需要提供 service_id".into()))?;
            let info = kernel.services().start(&project_key, &root, sid)?;
            json!({
                "mode": mode,
                "action": "start",
                "service": compact_service_info(&info),
                "truncated": false,
            })
        }
        "stop" => {
            let sid = service_id
                .ok_or_else(|| KernelError::InvalidInput("action=stop 需要提供 service_id".into()))?;
            let info = kernel.services().stop(&project_key, sid)?;
            json!({
                "mode": mode,
                "action": "stop",
                "service": compact_service_info(&info),
                "truncated": false,
            })
        }
        "restart" => {
            let sid = service_id.ok_or_else(|| {
                KernelError::InvalidInput("action=restart 需要提供 service_id".into())
            })?;
            let info = kernel.services().restart(&project_key, &root, sid)?;
            json!({
                "mode": mode,
                "action": "restart",
                "service": compact_service_info(&info),
                "truncated": false,
            })
        }
        "logs" => {
            let sid = service_id
                .ok_or_else(|| KernelError::InvalidInput("action=logs 需要提供 service_id".into()))?;
            let entries = kernel.services().logs(&project_key, sid, tail_lines)?;
            let clean_lines: Vec<String> = entries
                .into_iter()
                .map(|e| {
                    let clean = strip_ansi(&e.line);
                    format!("[{}] {}", e.timestamp, clean)
                })
                .collect();
            json!({
                "mode": mode,
                "action": "logs",
                "serviceId": sid,
                "lineCount": clean_lines.len(),
                "logs": clean_lines,
                "truncated": false,
            })
        }
        other => {
            return Err(KernelError::InvalidInput(format!(
                "无效的 service_manage action '{other}'，可选值：list, start, stop, restart, logs"
            )));
        }
    };

    Ok(enforce_json_byte_budget(out, BUDGET_SERVICE_MANAGE))
}

// ---- Tool 8: kova_terminal_snapshot (<= 16 KiB) ----

fn handle_terminal_snapshot(
    kernel: &KovaKernel,
    params: &Value,
    mode: &str,
) -> KernelResult<Value> {
    let session_id = param_str(params, "session_id", "sessionId");
    let tail_lines = param_usize(params, "tail_lines", "tailLines")
        .unwrap_or(120)
        .clamp(1, 1000);

    let sessions = kernel.pty_list();
    if mode == "standalone" && sessions.is_empty() {
        return Ok(json!({
            "mode": "standalone",
            "sessions": [],
            "message": "当前 Kova 桌面端未运行（独立无头模式），无法共享桌面实时内置终端。请启动 Kova 桌面端后重试。",
            "truncated": false,
        }));
    }

    let out = if let Some(sid) = session_id {
        let info = sessions
            .into_iter()
            .find(|s| s.session_id == sid)
            .ok_or_else(|| KernelError::NotFound(format!("未找到终端会话：{sid}")))?;
        let raw_clean = kernel.pty_read_clean_tail(sid, tail_lines)?;
        let content = strip_ansi(&raw_clean);
        json!({
            "mode": mode,
            "session": {
                "sessionId": info.session_id,
                "projectId": info.project_id,
                "title": info.title,
                "shell": info.shell,
                "cwd": info.cwd,
                "cols": info.cols,
                "rows": info.rows,
                "alive": info.alive,
                "exitCode": info.exit_code,
            },
            "tailLines": tail_lines,
            "content": content,
            "truncated": false,
        })
    } else {
        let compact: Vec<Value> = sessions
            .into_iter()
            .map(|s| {
                json!({
                    "sessionId": s.session_id,
                    "projectId": s.project_id,
                    "title": s.title,
                    "shell": s.shell,
                    "cwd": s.cwd,
                    "cols": s.cols,
                    "rows": s.rows,
                    "alive": s.alive,
                    "exitCode": s.exit_code,
                })
            })
            .collect();
        json!({
            "mode": mode,
            "total": compact.len(),
            "sessions": compact,
            "truncated": false,
        })
    };

    Ok(enforce_json_byte_budget(out, BUDGET_TERMINAL_SNAPSHOT))
}

// ---- Tool 9: kova_hardware_serial (<= 16 KiB) ----

fn map_whitelisted_flash_tool(requested: &str) -> Option<&'static str> {
    match requested.trim().to_lowercase().as_str() {
        "auto" => Some("auto"),
        "pio" | "platformio" => Some("pio"),
        "idf.py" => Some("idf.py"),
        "esptool" | "esptool.py" => Some("esptool"),
        "probe-rs" => Some("probe-rs"),
        "openocd" => Some("openocd"),
        "pyocd" => Some("pyocd"),
        "st-flash" => Some("st-flash"),
        "avrdude" => Some("avrdude"),
        "wchisp" => Some("wchisp"),
        "arduino-cli" => Some("arduino-cli"),
        "stm32_programmer_cli.exe" | "stm32-cli" => Some("stm32-cli"),
        "uv4.exe" | "keil-uv4" => Some("keil-uv4"),
        "jlink.exe" | "jlink" => Some("jlink"),
        _ => None,
    }
}

fn handle_hardware_serial(
    kernel: &KovaKernel,
    params: &Value,
    mode: &str,
) -> KernelResult<Value> {
    let action = param_str(params, "action", "action")
        .unwrap_or("list_ports")
        .to_lowercase();

    let out = match action.as_str() {
        "list_ports" => {
            let ports = kernel.list_serial_ports();
            let open = kernel.serial_list_open();
            json!({
                "mode": mode,
                "os": platform::current_os(),
                "action": "list_ports",
                "total": ports.len(),
                "ports": ports,
                "openPorts": open,
                "truncated": false,
            })
        }
        "list_toolchains" => {
            let toolchains = kernel.detect_hardware_toolchains();
            let available_count = toolchains.iter().filter(|t| t.available).count();
            json!({
                "mode": mode,
                "os": platform::current_os(),
                "action": "list_toolchains",
                "total": toolchains.len(),
                "availableCount": available_count,
                "toolchains": toolchains,
                "truncated": false,
            })
        }
        "read_tail" => {
            let tail_lines = param_usize(params, "tail_lines", "tailLines")
                .unwrap_or(100)
                .clamp(1, 500);
            let open_ports = kernel.serial_list_open();
            let port = param_str(params, "port", "port")
                .map(ToOwned::to_owned)
                .or_else(|| {
                    if open_ports.len() == 1 {
                        Some(open_ports[0].port_name.clone())
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    if mode == "standalone" {
                        KernelError::InvalidInput(
                            "当前处于离线无头模式且未打开串口监视，请启动 Kova 桌面端并打开串口监视后重试".into(),
                        )
                    } else {
                        KernelError::InvalidInput("请指定串口名称 port".into())
                    }
                })?;

            let raw = kernel.serial_read_text_tail(&port, tail_lines)?;
            let clean = strip_ansi(&raw);
            json!({
                "mode": mode,
                "action": "read_tail",
                "port": port,
                "tailLines": tail_lines,
                "content": clean,
                "truncated": false,
            })
        }
        "flash_capture" => {
            // Strict explicit confirmation guard
            if param_bool(params, "confirm", "confirm") != Some(true) {
                return Err(KernelError::InvalidInput(
                    "执行固件烧录属于高风险硬件写操作，必须显式传入 confirm: true 确认".into(),
                ));
            }

            let flash_cmd_raw = param_str(params, "flash_command", "flashCommand")
                .unwrap_or("auto");

            // Reject path traversal / arbitrary binaries
            if flash_cmd_raw.contains('/')
                || flash_cmd_raw.contains('\\')
                || flash_cmd_raw.contains("..")
                || flash_cmd_raw.chars().any(char::is_whitespace)
            {
                return Err(KernelError::InvalidInput(format!(
                    "不允许的烧录命令 '{flash_cmd_raw}'：仅允许白名单内的硬件烧录工具名"
                )));
            }

            let Some(canonical_id) = map_whitelisted_flash_tool(flash_cmd_raw) else {
                return Err(KernelError::InvalidInput(format!(
                    "烧录工具 '{flash_cmd_raw}' 不在受控硬件烧录白名单内（禁止通过此接口执行任意 shell 命令）"
                )));
            };

            // Verify tool is available on current OS via toolchain probe
            let detected = kernel.detect_hardware_toolchains();
            if canonical_id != "auto" {
                let is_available = detected
                    .iter()
                    .any(|t| t.id == canonical_id && t.available);
                if !is_available {
                    return Err(KernelError::NotFound(format!(
                        "当前系统 ({}) 未检测到已安装的烧录工具 '{}'，请先安装对应硬件工具链",
                        platform::current_os(),
                        flash_cmd_raw
                    )));
                }
            }

            let flash_args: Vec<String> = params
                .get("flash_args")
                .or_else(|| params.get("flashArgs"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            let port = param_str(params, "port", "port").map(ToOwned::to_owned);
            let capture_after_ms = param_u64(params, "capture_after_ms", "captureAfterMs")
                .unwrap_or(2000)
                .min(10_000);
            let cwd = param_str(params, "cwd", "cwd").map(ToOwned::to_owned);

            let res = kernel.flash_with_lease(FlashLeaseRequest {
                port_name: port,
                tool: canonical_id.to_string(),
                args: flash_args,
                cwd,
                project_id: None,
                firmware_path: param_str(params, "firmware_path", "firmwarePath")
                    .map(ToOwned::to_owned),
                chip: param_str(params, "chip", "chip").map(ToOwned::to_owned),
                baud_rate: param_u64(params, "baud_rate", "baudRate").map(|b| b as u32),
                flash_offset: param_str(params, "flash_offset", "flashOffset")
                    .map(ToOwned::to_owned),
                capture_after_ms,
            })?;

            json!({
                "mode": mode,
                "action": "flash_capture",
                "flashOk": res.flash_ok,
                "monitorWasActive": res.monitor_was_active,
                "monitorRestored": res.monitor_restored,
                "restoreError": res.restore_error,
                "toolUsed": res.tool_used,
                "commandDisplay": res.command_display,
                "exitCode": res.exit_code,
                "durationMs": res.duration_ms,
                "stdout": strip_ansi(&res.stdout),
                "stderr": strip_ansi(&res.stderr),
                "bootLogTail": strip_ansi(&res.boot_log_tail),
                "truncated": false,
            })
        }
        other => {
            return Err(KernelError::InvalidInput(format!(
                "无效的 hardware_serial action '{other}'，可选值：list_ports, list_toolchains, read_tail, flash_capture"
            )));
        }
    };

    Ok(enforce_json_byte_budget(out, BUDGET_HARDWARE_SERIAL))
}
