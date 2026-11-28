use chrono::Utc;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::diagnostics::{strip_ansi, DiagnosticsStore};
use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent};
use crate::platform;

const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024; // 16 MiB
const MAX_HISTORY_LINES: usize = 10_000;
const BATCH_FLUSH_MS: u64 = 16;
const BATCH_FLUSH_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub args: Vec<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyCreateRequest {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtySessionInfo {
    pub session_id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub shell: String,
    pub shell_path: String,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtySnapshot {
    pub session: PtySessionInfo,
    pub raw_buffer: String,
    pub total_bytes: usize,
}

struct PtyRingBuffer {
    buf: String,
    line_count: usize,
}

impl PtyRingBuffer {
    fn new() -> Self {
        Self {
            buf: String::new(),
            line_count: 0,
        }
    }

    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.buf.push_str(text);
        self.line_count += text.bytes().filter(|&b| b == b'\n').count();

        if self.buf.len() > MAX_HISTORY_BYTES {
            let excess = self.buf.len() - MAX_HISTORY_BYTES;
            let mut cut = excess;
            while cut < self.buf.len() && !self.buf.is_char_boundary(cut) {
                cut += 1;
            }
            let removed_newlines = self.buf[..cut].bytes().filter(|&b| b == b'\n').count();
            self.buf.drain(..cut);
            self.line_count = self.line_count.saturating_sub(removed_newlines);
        }

        if self.line_count > MAX_HISTORY_LINES {
            let excess_lines = self.line_count - MAX_HISTORY_LINES;
            let mut seen = 0usize;
            let mut cut = 0usize;
            for (idx, b) in self.buf.bytes().enumerate() {
                if b == b'\n' {
                    seen += 1;
                    if seen >= excess_lines {
                        cut = idx + 1;
                        break;
                    }
                }
            }
            if cut > 0 && cut <= self.buf.len() {
                self.buf.drain(..cut);
                self.line_count = self.line_count.saturating_sub(seen);
            }
        }
    }
}

struct PtySessionHandle {
    info: Arc<Mutex<PtySessionInfo>>,
    history: Arc<Mutex<PtyRingBuffer>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

pub struct PtyManager {
    events: EventBus,
    diagnostics: Arc<DiagnosticsStore>,
    sessions: Mutex<HashMap<String, Arc<PtySessionHandle>>>,
}

/// Enumerates interactive shells available on the current OS.
pub fn list_available_shells() -> Vec<ShellInfo> {
    let mut shells: Vec<ShellInfo> = Vec::new();

    #[cfg(unix)]
    {
        let user_shell = std::env::var("SHELL").unwrap_or_default();
        let candidates: &[(&str, &str, &[&str], &[&str])] = &[
            ("zsh", "Zsh", &["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"], &["-l"]),
            ("bash", "Bash", &["/bin/bash", "/usr/bin/bash", "/opt/homebrew/bin/bash"], &["-l"]),
            ("fish", "Fish", &["/opt/homebrew/bin/fish", "/usr/local/bin/fish", "/usr/bin/fish"], &["-l"]),
            ("nu", "Nushell", &["/opt/homebrew/bin/nu", "/usr/local/bin/nu", "/usr/bin/nu"], &[]),
            ("sh", "POSIX sh", &["/bin/sh"], &[]),
        ];

        for (id, name, extra_paths, args) in candidates {
            let found = platform::find_executable_in_path(id).or_else(|| {
                extra_paths
                    .iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file())
            });
            if let Some(path) = found {
                let path_str = path.to_string_lossy().into_owned();
                let is_default = !user_shell.is_empty()
                    && (user_shell == path_str
                        || Path::new(&user_shell)
                            .file_name()
                            .and_then(|s| s.to_str())
                            == Some(*id));
                shells.push(ShellInfo {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    path: path_str,
                    args: args.iter().map(|s| s.to_string()).collect(),
                    is_default,
                });
            }
        }
    }

    #[cfg(windows)]
    {
        let candidates: &[(&str, &str, &[&str], &[&str])] = &[
            ("pwsh", "PowerShell 7", &["pwsh.exe"], &["-NoLogo"]),
            ("powershell", "Windows PowerShell", &["powershell.exe"], &["-NoLogo"]),
            (
                "git-bash",
                "Git Bash",
                &[
                    r"C:\Program Files\Git\bin\bash.exe",
                    r"C:\Program Files (x86)\Git\bin\bash.exe",
                ],
                &["--login", "-i"],
            ),
            ("wsl", "WSL", &["wsl.exe"], &[]),
            ("cmd", "Command Prompt", &["cmd.exe"], &[]),
        ];

        for (id, name, probes, args) in candidates {
            let found = probes.iter().find_map(|p| {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb.is_file().then_some(pb)
                } else {
                    platform::find_executable_in_path(p)
                }
            });
            if let Some(path) = found {
                shells.push(ShellInfo {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    path: path.to_string_lossy().into_owned(),
                    args: args.iter().map(|s| s.to_string()).collect(),
                    is_default: false,
                });
            }
        }
    }

    if !shells.is_empty() && !shells.iter().any(|s| s.is_default) {
        shells[0].is_default = true;
    }

    shells
}

fn resolve_shell(requested: Option<&str>) -> KernelResult<ShellInfo> {
    let available = list_available_shells();
    if let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = available
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(req) || s.path == req)
        {
            return Ok(found.clone());
        }
        let pb = PathBuf::from(req);
        if pb.is_file() {
            let name = pb
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| req.to_string());
            return Ok(ShellInfo {
                id: name.clone(),
                name,
                path: req.to_string(),
                args: Vec::new(),
                is_default: false,
            });
        }
        return Err(KernelError::NotFound(format!("未找到指定 Shell：{req}")));
    }

    available
        .into_iter()
        .find(|s| s.is_default)
        .ok_or_else(|| KernelError::NotFound("当前系统未检测到可用的交互式 Shell".into()))
}

impl PtyManager {
    pub fn new(events: EventBus, diagnostics: Arc<DiagnosticsStore>) -> Self {
        Self {
            events,
            diagnostics,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn list_shells(&self) -> Vec<ShellInfo> {
        list_available_shells()
    }

    pub fn create(&self, req: PtyCreateRequest) -> KernelResult<PtySessionInfo> {
        let shell = resolve_shell(req.shell.as_deref())?;
        let cols = req.cols.unwrap_or(100).clamp(20, 500);
        let rows = req.rows.unwrap_or(28).clamp(5, 200);

        let cwd_path = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) => {
                let p = PathBuf::from(c);
                if p.is_dir() {
                    p
                } else {
                    platform::user_home_dir().unwrap_or_else(|_| PathBuf::from("."))
                }
            }
            None => platform::user_home_dir()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))),
        };
        let cwd_str = cwd_path.to_string_lossy().into_owned();

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| KernelError::Execution(format!("无法创建 PTY 会话：{e}")))?;

        let mut cmd = CommandBuilder::new(&shell.path);
        for arg in &shell.args {
            cmd.arg(arg);
        }
        cmd.cwd(&cwd_path);
        cmd.env("PATH", platform::resolved_user_path());
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Kova");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        for (k, v) in &req.env {
            cmd.env(k, v);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| KernelError::Execution(format!("无法启动终端 Shell '{}': {e}", shell.path)))?;
        let killer = child.clone_killer();
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| KernelError::Execution(format!("无法克隆 PTY 读取流：{e}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| KernelError::Execution(format!("无法获取 PTY 写入流：{e}")))?;

        let session_id = format!("pty_{}", Uuid::new_v4().simple());
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| shell.name.clone());

        let info = PtySessionInfo {
            session_id: session_id.clone(),
            project_id: req.project_id.clone(),
            title,
            shell: shell.id.clone(),
            shell_path: shell.path.clone(),
            cwd: cwd_str,
            cols,
            rows,
            alive: true,
            exit_code: None,
            created_at: Utc::now().to_rfc3339(),
        };

        let info_arc = Arc::new(Mutex::new(info.clone()));
        let history_arc = Arc::new(Mutex::new(PtyRingBuffer::new()));

        let handle = Arc::new(PtySessionHandle {
            info: Arc::clone(&info_arc),
            history: Arc::clone(&history_arc),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
        });

        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("pty sessions lock poisoned".into()))?;
            guard.insert(session_id.clone(), Arc::clone(&handle));
        }

        // Micro-batched reader -> emitter pipeline (16ms / 8 KiB) to prevent WebView IPC flooding
        let (tx, rx) = mpsc::channel::<Vec<u8>>();

        // Thread 1: raw PTY reader + child waiter
        let info_for_wait = Arc::clone(&info_arc);
        let events_for_exit = self.events.clone();
        let sid_for_exit = session_id.clone();
        std::thread::spawn(move || {
            let mut r = reader;
            let mut buf = [0u8; 4096];
            loop {
                match r.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            drop(tx);

            let exit_code = child.wait().ok().map(|st| st.exit_code() as i32);
            if let Ok(mut guard) = info_for_wait.lock() {
                guard.alive = false;
                guard.exit_code = exit_code;
            }
            events_for_exit.emit(KernelEvent::PtyExit {
                session_id: sid_for_exit,
                exit_code,
            });
        });

        // Thread 2: 16ms / 8 KiB UTF-8 safe micro-batcher -> history + diagnostics + event bus
        let events_for_batch = self.events.clone();
        let diag_for_batch = Arc::clone(&self.diagnostics);
        let history_for_batch = Arc::clone(&history_arc);
        let sid_for_batch = session_id.clone();
        let pid_for_batch = req.project_id.clone();
        std::thread::spawn(move || {
            let mut carry: Vec<u8> = Vec::new();
            let mut line_accum = String::new();

            let flush_chunk = |bytes: &mut Vec<u8>, carry: &mut Vec<u8>, line_accum: &mut String| {
                if bytes.is_empty() && carry.is_empty() {
                    return;
                }
                let mut combined = Vec::with_capacity(carry.len() + bytes.len());
                combined.extend_from_slice(carry);
                combined.extend_from_slice(bytes);
                bytes.clear();
                carry.clear();

                let text = decode_utf8_streaming(&combined, carry);
                if text.is_empty() {
                    return;
                }

                if let Ok(mut hist) = history_for_batch.lock() {
                    hist.push(&text);
                }

                // Feed complete lines into diagnostics store (source = "terminal")
                line_accum.push_str(&text);
                while let Some(nl_idx) = line_accum.find('\n') {
                    let line: String = line_accum.drain(..=nl_idx).collect();
                    diag_for_batch.ingest_line(
                        pid_for_batch.as_deref(),
                        "terminal",
                        Some(&sid_for_batch),
                        &line,
                    );
                }
                if line_accum.len() > 16 * 1024 {
                    line_accum.clear();
                }

                events_for_batch.emit(KernelEvent::PtyOutput {
                    session_id: sid_for_batch.clone(),
                    data: text,
                });
            };

            let mut pending: Vec<u8> = Vec::with_capacity(BATCH_FLUSH_BYTES);
            while let Ok(first) = rx.recv() {
                pending.extend_from_slice(&first);
                let deadline = Instant::now() + Duration::from_millis(BATCH_FLUSH_MS);
                while pending.len() < BATCH_FLUSH_BYTES {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    match rx.recv_timeout(deadline - now) {
                        Ok(more) => pending.extend_from_slice(&more),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                flush_chunk(&mut pending, &mut carry, &mut line_accum);
            }

            // Flush any leftover incomplete UTF-8 carry bytes on EOF
            if !carry.is_empty() {
                let tail = String::from_utf8_lossy(&carry).into_owned();
                if let Ok(mut hist) = history_for_batch.lock() {
                    hist.push(&tail);
                }
                events_for_batch.emit(KernelEvent::PtyOutput {
                    session_id: sid_for_batch.clone(),
                    data: tail,
                });
            }
            if !line_accum.trim().is_empty() {
                diag_for_batch.ingest_line(
                    pid_for_batch.as_deref(),
                    "terminal",
                    Some(&sid_for_batch),
                    &line_accum,
                );
            }
        });

        Ok(info)
    }

    pub fn write(&self, session_id: &str, data: &str) -> KernelResult<()> {
        let handle = self.get_handle(session_id)?;
        let mut writer = handle
            .writer
            .lock()
            .map_err(|_| KernelError::Internal("pty writer lock poisoned".into()))?;
        writer
            .write_all(data.as_bytes())
            .map_err(|e| KernelError::Execution(format!("写入 PTY 失败：{e}")))?;
        let _ = writer.flush();
        Ok(())
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> KernelResult<()> {
        let handle = self.get_handle(session_id)?;
        let safe_cols = cols.clamp(10, 500);
        let safe_rows = rows.clamp(3, 200);
        let master = handle
            .master
            .lock()
            .map_err(|_| KernelError::Internal("pty master lock poisoned".into()))?;
        master
            .resize(PtySize {
                rows: safe_rows,
                cols: safe_cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| KernelError::Execution(format!("调整 PTY 尺寸失败：{e}")))?;
        if let Ok(mut info) = handle.info.lock() {
            info.cols = safe_cols;
            info.rows = safe_rows;
        }
        Ok(())
    }

    pub fn close(&self, session_id: &str) -> KernelResult<bool> {
        let removed = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("pty sessions lock poisoned".into()))?;
            guard.remove(session_id)
        };
        if let Some(handle) = removed {
            if let Ok(mut killer) = handle.killer.lock() {
                let _ = killer.kill();
            }
            if let Ok(mut info) = handle.info.lock() {
                info.alive = false;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn list(&self) -> Vec<PtySessionInfo> {
        let Ok(guard) = self.sessions.lock() else {
            return Vec::new();
        };
        let mut list: Vec<PtySessionInfo> = guard
            .values()
            .filter_map(|h| h.info.lock().ok().map(|i| i.clone()))
            .collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    pub fn snapshot(&self, session_id: &str) -> KernelResult<PtySnapshot> {
        let handle = self.get_handle(session_id)?;
        let session = handle
            .info
            .lock()
            .map_err(|_| KernelError::Internal("pty info lock poisoned".into()))?
            .clone();
        let raw_buffer = handle
            .history
            .lock()
            .map_err(|_| KernelError::Internal("pty history lock poisoned".into()))?
            .buf
            .clone();
        let total_bytes = raw_buffer.len();
        Ok(PtySnapshot {
            session,
            raw_buffer,
            total_bytes,
        })
    }

    /// Returns the last `tail_lines` of a PTY session with all ANSI escape codes stripped.
    /// Designed for user copy-output and token-efficient M4 MCP snapshots.
    pub fn read_clean_tail(&self, session_id: &str, tail_lines: usize) -> KernelResult<String> {
        let snap = self.snapshot(session_id)?;
        let cleaned = strip_ansi(&snap.raw_buffer);
        let cap = if tail_lines == 0 { 100 } else { tail_lines.min(MAX_HISTORY_LINES) };
        let lines: Vec<&str> = cleaned.lines().collect();
        let start = lines.len().saturating_sub(cap);
        Ok(lines[start..].join("\n"))
    }

    pub fn shutdown(&self) {
        let handles: Vec<Arc<PtySessionHandle>> = {
            let Ok(mut guard) = self.sessions.lock() else {
                return;
            };
            guard.drain().map(|(_, v)| v).collect()
        };
        for handle in handles {
            if let Ok(mut killer) = handle.killer.lock() {
                let _ = killer.kill();
            }
            if let Ok(mut info) = handle.info.lock() {
                info.alive = false;
            }
        }
    }

    fn get_handle(&self, session_id: &str) -> KernelResult<Arc<PtySessionHandle>> {
        let guard = self
            .sessions
            .lock()
            .map_err(|_| KernelError::Internal("pty sessions lock poisoned".into()))?;
        guard
            .get(session_id)
            .cloned()
            .ok_or_else(|| KernelError::NotFound(format!("终端会话不存在：{session_id}")))
    }
}

/// Decodes valid UTF-8 prefix from a byte slice, placing any incomplete trailing UTF-8 sequence
/// into `carry` for the next chunk so multi-byte characters (e.g. CJK / emoji) are never corrupted.
fn decode_utf8_streaming(bytes: &[u8], carry: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut slice = bytes;
    while !slice.is_empty() {
        match std::str::from_utf8(slice) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    if let Ok(valid) = std::str::from_utf8(&slice[..valid_len]) {
                        out.push_str(valid);
                    }
                }
                match err.error_len() {
                    Some(bad_len) => {
                        out.push('\u{FFFD}');
                        slice = &slice[valid_len + bad_len..];
                    }
                    None => {
                        // Incomplete multi-byte sequence at end of chunk: keep for next batch
                        carry.extend_from_slice(&slice[valid_len..]);
                        break;
                    }
                }
            }
        }
    }
    out
}
