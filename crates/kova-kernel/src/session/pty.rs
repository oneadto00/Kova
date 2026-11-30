use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine;
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ExecutionScope;
use kova_protocol::session::{PtyCommandBlock, PtyCreateReq, PtyGridSnapshot, PtySessionInfo};
use kova_protocol::telemetry::{DiagnosticSeverity, KernelEvent};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use uuid::Uuid;

use crate::platform::{detect_user_shell, now_ms};
use crate::security::vault::Redactor;
use crate::session::osc::OscParser;
use crate::session::vt::{AlacrittyVtEngine, VtEngine};
use crate::session::zsh_init::ensure_zsh_init_dir;
use crate::telemetry::TelemetryEngine;

const MAX_RETAINED_BLOCKS: usize = 100;

struct PtySessionHandle {
    info: Mutex<PtySessionInfo>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    vt: Arc<Mutex<Box<dyn VtEngine>>>,
    seq: Arc<AtomicU64>,
    blocks: Arc<Mutex<VecDeque<PtyCommandBlock>>>,
    running: Arc<AtomicBool>,
    last_resize: Mutex<Instant>,
    child_killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
}

/// Manages daemon-owned persistent PTY sessions with authoritative VT snapshots & OSC 133 extraction.
pub struct PtyManager {
    kova_home: PathBuf,
    sessions: Mutex<HashMap<String, Arc<PtySessionHandle>>>,
    redactor: Redactor,
    telemetry: Arc<TelemetryEngine>,
}

impl PtyManager {
    pub fn new(kova_home: PathBuf, redactor: Redactor, telemetry: Arc<TelemetryEngine>) -> Self {
        Self {
            kova_home,
            sessions: Mutex::new(HashMap::new()),
            redactor,
            telemetry,
        }
    }

    pub fn create(&self, req: PtyCreateReq) -> Result<PtySessionInfo, RpcError> {
        let pty_system = native_pty_system();
        let cols = req.cols.max(20);
        let rows = req.rows.max(5);

        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| RpcError::internal(format!("openpty failed: {e}")))?;

        let shell = req
            .shell
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(detect_user_shell);

        let mut cmd = CommandBuilder::new(&shell);
        if req.args.is_empty() {
            // Launch realistic interactive login shell on Unix when user didn't pass custom args.
            #[cfg(unix)]
            if is_zsh_path(&shell) {
                cmd.arg("-i");
            }
        } else {
            for arg in &req.args {
                cmd.arg(arg);
            }
        }

        if let Some(ref cwd) = req.cwd {
            cmd.cwd(Path::new(cwd));
        }

        // Standard terminal identity + UTF-8 locale.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if std::env::var("LANG").is_err() && !req.env.contains_key("LANG") {
            cmd.env("LANG", "en_US.UTF-8");
        }

        for (k, v) in &req.env {
            cmd.env(k, v);
        }

        // Non-intrusive ZDOTDIR bootstrap for zsh unless `raw_pty: true`.
        if !req.raw_pty && is_zsh_path(&shell) {
            let init_dir = ensure_zsh_init_dir(&self.kova_home)?;
            let orig_zdotdir = req
                .env
                .get("ZDOTDIR")
                .cloned()
                .or_else(|| std::env::var("ZDOTDIR").ok());
            match orig_zdotdir {
                Some(orig) => {
                    cmd.env("KOVA_USER_ZDOTDIR", orig);
                    cmd.env("KOVA_USER_ZDOTDIR_WAS_SET", "1");
                }
                None => {
                    let home = req
                        .env
                        .get("HOME")
                        .cloned()
                        .or_else(|| std::env::var("HOME").ok())
                        .unwrap_or_default();
                    cmd.env("KOVA_USER_ZDOTDIR", home);
                    cmd.env("KOVA_USER_ZDOTDIR_WAS_SET", "0");
                }
            }
            cmd.env("ZDOTDIR", init_dir.to_string_lossy().as_ref());
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| RpcError::internal(format!("failed spawning PTY shell `{shell}`: {e}")))?;

        let pid = child.process_id();
        let child_killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| RpcError::internal(format!("failed cloning PTY reader: {e}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| RpcError::internal(format!("failed taking PTY writer: {e}")))?;

        let session_id = format!("pty-{}", Uuid::new_v4().simple());
        let info = PtySessionInfo {
            session_id: session_id.clone(),
            scope: req.scope.clone(),
            title: req.title.unwrap_or_else(|| shell.clone()),
            shell: shell.clone(),
            cwd: req.cwd.clone(),
            cols,
            rows,
            pid,
            running: true,
            raw_pty: req.raw_pty,
            created_at: now_ms(),
        };

        let vt: Arc<Mutex<Box<dyn VtEngine>>> =
            Arc::new(Mutex::new(Box::new(AlacrittyVtEngine::new(cols, rows))));
        let seq = Arc::new(AtomicU64::new(0));
        let blocks = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RETAINED_BLOCKS)));
        let running = Arc::new(AtomicBool::new(true));

        let handle = Arc::new(PtySessionHandle {
            info: Mutex::new(info.clone()),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            vt: Arc::clone(&vt),
            seq: Arc::clone(&seq),
            blocks: Arc::clone(&blocks),
            running: Arc::clone(&running),
            last_resize: Mutex::new(Instant::now()),
            child_killer: Mutex::new(child_killer),
        });

        self.sessions
            .lock()
            .unwrap()
            .insert(session_id.clone(), Arc::clone(&handle));

        // Background PTY output pump -> VT state machine + OSC 133 parser + EventBus + Diagnostics.
        let pump_sid = session_id.clone();
        let pump_scope = req.scope.clone();
        let pump_telemetry = Arc::clone(&self.telemetry);
        let pump_redactor = self.redactor.clone();
        let pump_handle = Arc::clone(&handle);

        std::thread::Builder::new()
            .name(format!(
                "kova-pty-{}",
                &session_id[..10.min(session_id.len())]
            ))
            .spawn(move || {
                let mut osc = OscParser::new(pump_sid.clone(), pump_redactor);
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let chunk = &buf[..n];
                            {
                                let mut vt_guard = pump_handle.vt.lock().unwrap();
                                vt_guard.feed(chunk);
                            }
                            pump_handle.seq.fetch_add(1, Ordering::SeqCst);

                            let finished_blocks = osc.feed(chunk);
                            if let Some(cwd) = osc.current_cwd() {
                                pump_handle.info.lock().unwrap().cwd = Some(cwd);
                            }

                            for block in finished_blocks {
                                {
                                    let mut q = pump_handle.blocks.lock().unwrap();
                                    if q.len() >= MAX_RETAINED_BLOCKS {
                                        q.pop_front();
                                    }
                                    q.push_back(block.clone());
                                }
                                pump_telemetry.event_bus.emit(
                                    pump_scope.clone(),
                                    KernelEvent::PtyCommandFinished {
                                        block: block.clone(),
                                    },
                                );

                                // Non-zero exit codes automatically enter the P4 Diagnostic Bus.
                                if let Some(code) = block.exit_code {
                                    if code != 0 {
                                        pump_telemetry.diagnostics.ingest_structured(
                                            pump_scope.clone(),
                                            DiagnosticSeverity::Error,
                                            &format!("pty:{pump_sid}"),
                                            &format!(
                                                "Terminal command `{}` exited with code {code}",
                                                if block.command.is_empty() {
                                                    "<command>"
                                                } else {
                                                    &block.command
                                                }
                                            ),
                                            &block.clean_output,
                                            None,
                                            None,
                                            None,
                                            Vec::new(),
                                        );
                                    }
                                }
                            }

                            let encoded = base64::engine::general_purpose::STANDARD.encode(chunk);
                            pump_telemetry.event_bus.emit(
                                pump_scope.clone(),
                                KernelEvent::PtyOutput {
                                    session_id: pump_sid.clone(),
                                    data_base64: encoded,
                                },
                            );
                        }
                        Err(_) => break,
                    }
                }

                let exit_code = child.wait().ok().map(|s| s.exit_code() as i32);
                pump_handle.running.store(false, Ordering::SeqCst);
                pump_handle.info.lock().unwrap().running = false;
                pump_telemetry.event_bus.emit(
                    pump_scope,
                    KernelEvent::PtyExited {
                        session_id: pump_sid,
                        exit_code,
                    },
                );
            })
            .map_err(|e| RpcError::internal(format!("failed spawning PTY reader thread: {e}")))?;

        Ok(info)
    }

    pub fn list(&self) -> Vec<PtySessionInfo> {
        let sessions = self.sessions.lock().unwrap();
        let mut out: Vec<PtySessionInfo> = sessions
            .values()
            .map(|h| h.info.lock().unwrap().clone())
            .collect();
        out.sort_by_key(|s| s.created_at);
        out
    }

    pub fn write(&self, session_id: &str, data: &[u8]) -> Result<(), RpcError> {
        let handle = self.get_handle(session_id)?;
        let mut writer = handle.writer.lock().unwrap();
        writer
            .write_all(data)
            .and_then(|_| writer.flush())
            .map_err(|e| RpcError::internal(format!("PTY write failed: {e}")))
    }

    /// Atomically updates both MasterPty dimensions and the authoritative VT grid state machine.
    pub fn resize(
        &self,
        session_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<PtySessionInfo, RpcError> {
        let handle = self.get_handle(session_id)?;
        let safe_cols = cols.max(20);
        let safe_rows = rows.max(5);

        {
            let mut info = handle.info.lock().unwrap();
            if info.cols == safe_cols && info.rows == safe_rows {
                return Ok(info.clone());
            }
            info.cols = safe_cols;
            info.rows = safe_rows;
        }

        *handle.last_resize.lock().unwrap() = Instant::now();
        handle
            .master
            .lock()
            .unwrap()
            .resize(PtySize {
                rows: safe_rows,
                cols: safe_cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| RpcError::internal(format!("PTY resize failed: {e}")))?;

        handle.vt.lock().unwrap().resize(safe_cols, safe_rows);
        handle.seq.fetch_add(1, Ordering::SeqCst);

        let updated = handle.info.lock().unwrap().clone();
        Ok(updated)
    }

    /// Returns the authoritative daemon-side VT grid snapshot (immune to UI close/reopen corruption).
    pub fn snapshot(&self, session_id: &str) -> Result<PtyGridSnapshot, RpcError> {
        let handle = self.get_handle(session_id)?;
        let seq = handle.seq.load(Ordering::SeqCst);
        let snap = handle.vt.lock().unwrap().snapshot(session_id, seq);
        Ok(snap)
    }

    /// Returns recent OSC 133 command blocks (ANSI-stripped & secret-redacted).
    pub fn recent_blocks(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<PtyCommandBlock>, RpcError> {
        let handle = self.get_handle(session_id)?;
        let guard = handle.blocks.lock().unwrap();
        let take = limit.clamp(1, MAX_RETAINED_BLOCKS);
        let start = guard.len().saturating_sub(take);
        Ok(guard.iter().skip(start).cloned().collect())
    }

    pub fn close(&self, session_id: &str) -> Result<bool, RpcError> {
        let removed = self.sessions.lock().unwrap().remove(session_id);
        if let Some(handle) = removed {
            let _ = handle.child_killer.lock().unwrap().kill();
            handle.running.store(false, Ordering::SeqCst);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn shutdown_all(&self) {
        let drained: Vec<Arc<PtySessionHandle>> = {
            let mut map = self.sessions.lock().unwrap();
            map.drain().map(|(_, v)| v).collect()
        };
        for handle in drained {
            let _ = handle.child_killer.lock().unwrap().kill();
            handle.running.store(false, Ordering::SeqCst);
        }
    }

    pub fn count_by_scope(&self, scope: &ExecutionScope) -> usize {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .filter(|h| &h.info.lock().unwrap().scope == scope)
            .count()
    }

    fn get_handle(&self, session_id: &str) -> Result<Arc<PtySessionHandle>, RpcError> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("PTY session `{session_id}` not found")))
    }
}

fn is_zsh_path(shell: &str) -> bool {
    Path::new(shell)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name == "zsh" || name == "zsh.exe")
}
