use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::diagnostics::DiagnosticsStore;
use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent, OutputStream, TaskRunRecord, TaskStatus};
use crate::platform::{self, ProcessTreeHandle};
use crate::storage::Storage;

pub use crate::platform::resolved_user_path;

const MAX_TAIL_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecRequest {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub stdin: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub module_id: Option<String>,
    #[serde(default)]
    pub action_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default = "default_record_activity")]
    pub record_activity: bool,
}

fn default_record_activity() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecOutput {
    pub run_id: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub command_display: String,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineOutput {
    pub ok: bool,
    pub steps: Vec<ExecOutput>,
    pub duration_ms: u64,
}

struct RunningTask {
    handle: ProcessTreeHandle,
    cancelled: Arc<AtomicBool>,
    record: TaskRunRecord,
}

pub struct ExecutionEngine {
    events: EventBus,
    storage: Arc<Storage>,
    diagnostics: Option<Arc<DiagnosticsStore>>,
    active: Mutex<HashMap<String, RunningTask>>,
}

impl ExecutionEngine {
    pub fn new(events: EventBus, storage: Arc<Storage>) -> Self {
        Self {
            events,
            storage,
            diagnostics: None,
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_diagnostics(
        events: EventBus,
        storage: Arc<Storage>,
        diagnostics: Arc<DiagnosticsStore>,
    ) -> Self {
        Self {
            events,
            storage,
            diagnostics: Some(diagnostics),
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn active_runs(&self) -> Vec<TaskRunRecord> {
        self.active
            .lock()
            .map(|m| m.values().map(|t| t.record.clone()).collect())
            .unwrap_or_default()
    }

    pub fn cancel(&self, run_id: &str) -> KernelResult<bool> {
        let info = {
            let guard = self
                .active
                .lock()
                .map_err(|_| KernelError::Internal("active task lock poisoned".into()))?;
            guard
                .get(run_id)
                .map(|t| (t.handle.clone(), Arc::clone(&t.cancelled)))
        };

        if let Some((handle, flag)) = info {
            flag.store(true, Ordering::SeqCst);
            handle.terminate();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn run(&self, req: ExecRequest) -> KernelResult<ExecOutput> {
        if req.command.trim().is_empty() {
            return Err(KernelError::InvalidInput("command cannot be empty".into()));
        }

        let run_id = format!("run_{}", Uuid::new_v4().simple());
        let command_display = format_command_display(&req.command, &req.args);
        let cwd_path = req
            .cwd
            .clone()
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .or_else(|_| platform::user_home_dir().map_err(|e| std::io::Error::other(e.to_string())))
                    .unwrap_or_else(|_| PathBuf::from("."))
            });
        let cwd_str = cwd_path.to_string_lossy().to_string();
        let title = req
            .title
            .clone()
            .unwrap_or_else(|| command_display.clone());
        let started_at = Utc::now().to_rfc3339();
        let start_instant = Instant::now();

        let mut record = TaskRunRecord {
            run_id: run_id.clone(),
            project_id: req.project_id.clone(),
            module_id: req.module_id.clone(),
            action_id: req.action_id.clone(),
            title,
            command_display: command_display.clone(),
            cwd: cwd_str,
            status: TaskStatus::Running,
            exit_code: None,
            duration_ms: 0,
            output_tail: String::new(),
            started_at,
            finished_at: None,
        };

        let mut cmd = Command::new(&req.command);
        cmd.args(&req.args)
            .current_dir(&cwd_path)
            .env("PATH", platform::resolved_user_path())
            .env("TERM", "dumb")
            .env("GIT_TERMINAL_PROMPT", "0")
            .envs(&req.env)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if req.stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        platform::configure_command_for_process_tree(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            KernelError::Execution(format!("failed to execute '{}': {e}", req.command))
        })?;
        let proc_handle = ProcessTreeHandle::attach(&child);
        let cancelled = Arc::new(AtomicBool::new(false));

        if req.record_activity {
            if let Ok(mut guard) = self.active.lock() {
                guard.insert(
                    run_id.clone(),
                    RunningTask {
                        handle: proc_handle.clone(),
                        cancelled: Arc::clone(&cancelled),
                        record: record.clone(),
                    },
                );
            }
            let _ = self.storage.save_task_run(&record);
            self.events.emit(KernelEvent::TaskStarted {
                run: record.clone(),
            });
        } else if let Ok(mut guard) = self.active.lock() {
            guard.insert(
                run_id.clone(),
                RunningTask {
                    handle: proc_handle.clone(),
                    cancelled: Arc::clone(&cancelled),
                    record: record.clone(),
                },
            );
        }

        if let Some(input) = req.stdin.as_deref() {
            if let Some(mut stdin_pipe) = child.stdin.take() {
                let _ = stdin_pipe.write_all(input.as_bytes());
            }
        }

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let stream_live = req.stream && req.record_activity;

        let stdout_buf = Arc::new(Mutex::new(String::new()));
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let combined_tail = Arc::new(Mutex::new(String::new()));

        let out_handle = stdout_pipe.map(|pipe| {
            let events = self.events.clone();
            let rid = run_id.clone();
            let buf = Arc::clone(&stdout_buf);
            let tail = Arc::clone(&combined_tail);
            std::thread::spawn(move || {
                pump_stream(pipe, OutputStream::Stdout, stream_live, &events, &rid, &buf, &tail);
            })
        });

        let err_handle = stderr_pipe.map(|pipe| {
            let events = self.events.clone();
            let rid = run_id.clone();
            let buf = Arc::clone(&stderr_buf);
            let tail = Arc::clone(&combined_tail);
            std::thread::spawn(move || {
                pump_stream(pipe, OutputStream::Stderr, stream_live, &events, &rid, &buf, &tail);
            })
        });

        let timeout = req.timeout_ms.map(Duration::from_millis);
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if let Some(limit) = timeout {
                        if start_instant.elapsed() >= limit {
                            timed_out = true;
                            proc_handle.terminate();
                            let _ = child.kill();
                            break child.wait().map_err(KernelError::Io)?;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    let _ = self.active.lock().map(|mut g| g.remove(&run_id));
                    return Err(KernelError::Io(e));
                }
            }
        };

        if let Some(h) = out_handle {
            let _ = h.join();
        }
        if let Some(h) = err_handle {
            let _ = h.join();
        }

        if let Ok(mut guard) = self.active.lock() {
            guard.remove(&run_id);
        }

        let duration_ms = start_instant.elapsed().as_millis() as u64;
        let was_cancelled = cancelled.load(Ordering::SeqCst);
        let exit_code = status.code();
        let stdout = stdout_buf
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let mut stderr = stderr_buf
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        if timed_out {
            if !stderr.is_empty() && !stderr.ends_with('\n') {
                stderr.push('\n');
            }
            stderr.push_str("command timed out");
        }

        let ok = status.success() && !was_cancelled && !timed_out;

        if req.record_activity {
            if let Some(ref diag) = self.diagnostics {
                let mut extracted = 0usize;
                if !stderr.is_empty() {
                    extracted += diag.ingest_text(
                        req.project_id.as_deref(),
                        "task",
                        req.action_id.as_deref(),
                        &stderr,
                    );
                }
                if !stdout.is_empty() {
                    extracted += diag.ingest_text(
                        req.project_id.as_deref(),
                        "task",
                        req.action_id.as_deref(),
                        &stdout,
                    );
                }
                if !ok && !was_cancelled && extracted == 0 {
                    let tail = if !stderr.trim().is_empty() {
                        stderr.as_str()
                    } else {
                        stdout.as_str()
                    };
                    diag.record_nonzero_exit(
                        req.project_id.as_deref(),
                        "task",
                        req.action_id.as_deref(),
                        &record.title,
                        exit_code,
                        tail,
                    );
                }
            }

            record.status = if was_cancelled {
                TaskStatus::Cancelled
            } else if ok {
                TaskStatus::Succeeded
            } else {
                TaskStatus::Failed
            };
            record.exit_code = exit_code;
            record.duration_ms = duration_ms;
            record.finished_at = Some(Utc::now().to_rfc3339());
            record.output_tail = combined_tail
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();

            let _ = self.storage.save_task_run(&record);
            self.events.emit(KernelEvent::TaskFinished {
                run: record.clone(),
            });
        }

        Ok(ExecOutput {
            run_id,
            ok,
            exit_code,
            stdout,
            stderr,
            duration_ms,
            command_display,
            cancelled: was_cancelled,
        })
    }

    pub fn run_pipeline(
        &self,
        steps: Vec<ExecRequest>,
        stop_on_error: bool,
    ) -> KernelResult<PipelineOutput> {
        let started = Instant::now();
        let mut results = Vec::with_capacity(steps.len());
        let mut all_ok = true;
        for step in steps {
            let out = self.run(step)?;
            let step_ok = out.ok;
            results.push(out);
            if !step_ok {
                all_ok = false;
                if stop_on_error {
                    break;
                }
            }
        }
        Ok(PipelineOutput {
            ok: all_ok,
            steps: results,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

fn pump_stream<R: Read>(
    pipe: R,
    stream_kind: OutputStream,
    emit_live: bool,
    events: &EventBus,
    run_id: &str,
    full_buf: &Arc<Mutex<String>>,
    combined_tail: &Arc<Mutex<String>>,
) {
    let mut reader = BufReader::new(pipe);
    let mut chunk = [0u8; 4096];
    let mut pending_line = Vec::<u8>::new();

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let slice = &chunk[..n];
                let text = String::from_utf8_lossy(slice);
                if let Ok(mut guard) = full_buf.lock() {
                    guard.push_str(&text);
                }
                append_tail(combined_tail, &text);

                if emit_live {
                    for &b in slice {
                        if b == b'\n' || b == b'\r' {
                            if !pending_line.is_empty() {
                                let line = String::from_utf8_lossy(&pending_line).into_owned();
                                pending_line.clear();
                                events.emit(KernelEvent::TaskOutput {
                                    run_id: run_id.to_string(),
                                    stream: stream_kind,
                                    line,
                                    timestamp: Utc::now().to_rfc3339(),
                                });
                            }
                        } else {
                            pending_line.push(b);
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }

    if emit_live && !pending_line.is_empty() {
        let line = String::from_utf8_lossy(&pending_line).into_owned();
        events.emit(KernelEvent::TaskOutput {
            run_id: run_id.to_string(),
            stream: stream_kind,
            line,
            timestamp: Utc::now().to_rfc3339(),
        });
    }
}

fn append_tail(tail: &Arc<Mutex<String>>, text: &str) {
    if let Ok(mut guard) = tail.lock() {
        guard.push_str(text);
        if guard.len() > MAX_TAIL_BYTES {
            let excess = guard.len() - MAX_TAIL_BYTES;
            let mut cut = excess;
            while cut < guard.len() && !guard.is_char_boundary(cut) {
                cut += 1;
            }
            guard.drain(..cut);
        }
    }
}

pub fn format_command_display(command: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(shell_quote(command));
    for arg in args {
        parts.push(shell_quote(arg));
    }
    parts.join(" ")
}

fn shell_quote(raw: &str) -> String {
    if raw.is_empty() {
        return "''".to_string();
    }
    if raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '=' | '@' | '+' | ','))
    {
        raw.to_string()
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}
