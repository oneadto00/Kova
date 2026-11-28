use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::diagnostics::DiagnosticsStore;
use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent, OutputStream};
use crate::platform::{self, ProcessTreeHandle};

const MAX_LOG_LINES_PER_SERVICE: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceStatus {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Unknown,
    Passing,
    Failing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HealthProbe {
    Tcp {
        host: String,
        port: u16,
    },
    Http {
        url: String,
    },
    Docker {
        service: String,
        #[serde(rename = "composeFile")]
        compose_file: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDefinition {
    pub id: String,
    pub name: String,
    pub kind: String, // "frontend" | "backend" | "database" | "docker" | "worker" | "build"
    pub source: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub health_probe: Option<HealthProbe>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortOwnerInfo {
    pub port: u16,
    pub pid: u32,
    pub process_name: String,
    pub user: Option<String>,
    pub address: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub definition: ServiceDefinition,
    pub project_id: String,
    pub status: ServiceStatus,
    pub health: HealthStatus,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub started_at: Option<String>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub port_conflicts: Vec<PortOwnerInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLogEntry {
    pub service_id: String,
    pub stream: OutputStream,
    pub line: String,
    pub timestamp: String,
}

struct ManagedService {
    info: Arc<Mutex<ServiceInfo>>,
    logs: Arc<Mutex<VecDeque<ServiceLogEntry>>>,
    process: Mutex<Option<ProcessTreeHandle>>,
    stop_flag: Arc<AtomicBool>,
    probe_stop: Mutex<Option<Arc<AtomicBool>>>,
}

impl ManagedService {
    fn new(project_id: &str, definition: ServiceDefinition) -> Self {
        Self {
            info: Arc::new(Mutex::new(ServiceInfo {
                definition,
                project_id: project_id.to_string(),
                status: ServiceStatus::Stopped,
                health: HealthStatus::Unknown,
                pid: None,
                exit_code: None,
                started_at: None,
                last_error: None,
                port_conflicts: Vec::new(),
            })),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(256))),
            process: Mutex::new(None),
            stop_flag: Arc::new(AtomicBool::new(false)),
            probe_stop: Mutex::new(None),
        }
    }

    fn snapshot_info(&self) -> ServiceInfo {
        self.info.lock().map(|g| g.clone()).unwrap_or_else(|e| e.into_inner().clone())
    }
}

pub struct ServiceManager {
    events: EventBus,
    diagnostics: Arc<DiagnosticsStore>,
    /// Keyed by `(project_id, service_id)`
    services: Mutex<HashMap<(String, String), Arc<ManagedService>>>,
}

impl ServiceManager {
    pub fn new(events: EventBus, diagnostics: Arc<DiagnosticsStore>) -> Self {
        Self {
            events,
            diagnostics,
            services: Mutex::new(HashMap::new()),
        }
    }

    /// Pure read-only DNA scanner: discovers services from project manifests without executing any scripts.
    pub fn discover(&self, project_root: &Path) -> Vec<ServiceDefinition> {
        discover_project_services(project_root)
    }

    /// Discovers project services, syncs definitions into manager state, checks port conflicts
    /// for stopped services, and returns current status list.
    pub fn list(&self, project_id: &str, project_root: &Path) -> Vec<ServiceInfo> {
        let defs = discover_project_services(project_root);
        let discovered_ids: HashSet<String> = defs.iter().map(|d| d.id.clone()).collect();

        let entries: Vec<Arc<ManagedService>> = {
            let Ok(mut guard) = self.services.lock() else {
                return Vec::new();
            };

            let mut ordered = Vec::with_capacity(defs.len());
            for def in defs {
                let key = (project_id.to_string(), def.id.clone());
                let svc = guard
                    .entry(key)
                    .or_insert_with(|| Arc::new(ManagedService::new(project_id, def.clone())))
                    .clone();
                if let Ok(mut info) = svc.info.lock() {
                    if matches!(info.status, ServiceStatus::Stopped | ServiceStatus::Failed) {
                        info.definition = def;
                    }
                }
                ordered.push(svc);
            }

            // Include any still-running services even if manifest temporarily changed
            for ((pid, sid), svc) in guard.iter() {
                if pid == project_id && !discovered_ids.contains(sid) {
                    let st = svc.snapshot_info().status;
                    if matches!(
                        st,
                        ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
                    ) {
                        ordered.push(Arc::clone(svc));
                    }
                }
            }
            ordered
        };

        entries
            .into_iter()
            .map(|svc| {
                let mut info = svc.snapshot_info();
                if matches!(info.status, ServiceStatus::Stopped | ServiceStatus::Failed)
                    && !info.definition.ports.is_empty()
                {
                    let mut conflicts = Vec::new();
                    for &port in &info.definition.ports {
                        if let Ok(owners) = inspect_port(port) {
                            conflicts.extend(owners);
                        }
                    }
                    info.port_conflicts = conflicts;
                }
                info
            })
            .collect()
    }

    pub fn start(
        &self,
        project_id: &str,
        project_root: &Path,
        service_id: &str,
    ) -> KernelResult<ServiceInfo> {
        // Ensure definitions are synced
        let _ = self.list(project_id, project_root);

        let svc = {
            let guard = self
                .services
                .lock()
                .map_err(|_| KernelError::Internal("services lock poisoned".into()))?;
            guard
                .get(&(project_id.to_string(), service_id.to_string()))
                .cloned()
                .ok_or_else(|| KernelError::NotFound(format!("未找到服务：{service_id}")))?
        };

        let def = {
            let info = svc
                .info
                .lock()
                .map_err(|_| KernelError::Internal("service info lock poisoned".into()))?;
            if matches!(info.status, ServiceStatus::Running | ServiceStatus::Starting) {
                return Ok(info.clone());
            }
            info.definition.clone()
        };

        // Port Guard: check declared ports before launching
        let mut conflicts = Vec::new();
        for &port in &def.ports {
            if let Ok(owners) = inspect_port(port) {
                conflicts.extend(owners);
            }
        }
        if !conflicts.is_empty() {
            let first = &conflicts[0];
            let err_msg = format!(
                "端口 {} 已被进程 {} (PID {}) 占用，请先释放端口后再启动",
                first.port, first.process_name, first.pid
            );
            let snapshot = {
                let mut info = svc
                    .info
                    .lock()
                    .map_err(|_| KernelError::Internal("service info lock poisoned".into()))?;
                info.status = ServiceStatus::Failed;
                info.health = HealthStatus::Failing;
                info.last_error = Some(err_msg.clone());
                info.port_conflicts = conflicts;
                info.clone()
            };
            self.events.emit(KernelEvent::ServiceStatusChanged {
                project_id: project_id.to_string(),
                service: Box::new(snapshot),
            });
            return Err(KernelError::Execution(err_msg));
        }

        // Prepare process launch (argument vector mode only — no shell interpolation)
        let cwd_path = PathBuf::from(&def.cwd);
        let resolved_exe = if !def.command.contains('/') && !def.command.contains('\\') {
            platform::find_executable_in_path(&def.command)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| def.command.clone())
        } else {
            def.command.clone()
        };
        let mut cmd = Command::new(&resolved_exe);
        cmd.args(&def.args)
            .current_dir(if cwd_path.is_dir() { &cwd_path } else { project_root })
            .env("PATH", platform::resolved_user_path())
            .env("FORCE_COLOR", "0")
            .envs(&def.env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::configure_command_for_process_tree(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            let msg = format!("启动服务 '{}' 失败（{}）：{e}", def.name, def.command);
            if let Ok(mut info) = svc.info.lock() {
                info.status = ServiceStatus::Failed;
                info.last_error = Some(msg.clone());
            }
            KernelError::Execution(msg)
        })?;

        let proc_handle = ProcessTreeHandle::attach(&child);
        let pid = proc_handle.pid();

        svc.stop_flag.store(false, Ordering::SeqCst);
        if let Ok(mut p) = svc.process.lock() {
            *p = Some(proc_handle.clone());
        }

        let initial_status = if def.health_probe.is_some() {
            ServiceStatus::Starting
        } else {
            ServiceStatus::Running
        };

        let snapshot = {
            let mut info = svc
                .info
                .lock()
                .map_err(|_| KernelError::Internal("service info lock poisoned".into()))?;
            info.status = initial_status;
            info.health = HealthStatus::Unknown;
            info.pid = Some(pid);
            info.exit_code = None;
            info.started_at = Some(Utc::now().to_rfc3339());
            info.last_error = None;
            info.port_conflicts.clear();
            info.clone()
        };
        self.events.emit(KernelEvent::ServiceStatusChanged {
            project_id: project_id.to_string(),
            service: Box::new(snapshot.clone()),
        });

        // Pipe stdout & stderr -> ring buffer + ServiceLog event + DiagnosticsStore
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        if let Some(out) = stdout_pipe {
            spawn_log_pump(
                out,
                OutputStream::Stdout,
                project_id.to_string(),
                def.id.clone(),
                Arc::clone(&svc.logs),
                self.events.clone(),
                Arc::clone(&self.diagnostics),
            );
        }
        if let Some(err) = stderr_pipe {
            spawn_log_pump(
                err,
                OutputStream::Stderr,
                project_id.to_string(),
                def.id.clone(),
                Arc::clone(&svc.logs),
                self.events.clone(),
                Arc::clone(&self.diagnostics),
            );
        }

        // Launch health probe worker if configured
        let probe_stop = Arc::new(AtomicBool::new(false));
        if let Ok(mut pg) = svc.probe_stop.lock() {
            if let Some(old) = pg.replace(Arc::clone(&probe_stop)) {
                old.store(true, Ordering::SeqCst);
            }
        }
        if let Some(probe) = def.health_probe.clone() {
            let info_arc = Arc::clone(&svc.info);
            let events = self.events.clone();
            let pid_owned = project_id.to_string();
            let stop_probe = Arc::clone(&probe_stop);
            std::thread::spawn(move || {
                let mut consecutive_fail = 0u32;
                let mut ever_passed = false;
                while !stop_probe.load(Ordering::SeqCst) {
                    let ok = run_health_probe(&probe);
                    let mut should_emit = None;
                    if let Ok(mut info) = info_arc.lock() {
                        if matches!(info.status, ServiceStatus::Stopped | ServiceStatus::Stopping | ServiceStatus::Failed) {
                            break;
                        }
                        if ok {
                            ever_passed = true;
                            consecutive_fail = 0;
                            let changed = info.health != HealthStatus::Passing
                                || info.status != ServiceStatus::Running;
                            info.health = HealthStatus::Passing;
                            info.status = ServiceStatus::Running;
                            if changed {
                                should_emit = Some(info.clone());
                            }
                        } else {
                            consecutive_fail += 1;
                            if ((ever_passed && consecutive_fail >= 2) || consecutive_fail >= 20)
                                && info.health != HealthStatus::Failing
                            {
                                info.health = HealthStatus::Failing;
                                should_emit = Some(info.clone());
                            }
                        }
                    } else {
                        break;
                    }
                    if let Some(s) = should_emit {
                        events.emit(KernelEvent::ServiceStatusChanged {
                            project_id: pid_owned.clone(),
                            service: Box::new(s),
                        });
                    }
                    let sleep_ms = if ever_passed { 2000 } else { 250 };
                    for _ in 0..(sleep_ms / 50) {
                        if stop_probe.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            });
        }

        // Waiter thread to detect child exit and update status + diagnostics
        {
            let svc_arc = Arc::clone(&svc);
            let events = self.events.clone();
            let diag = Arc::clone(&self.diagnostics);
            let pid_owned = project_id.to_string();
            let sid_owned = def.id.clone();
            let sname = def.name.clone();
            let probe_stop_wait = Arc::clone(&probe_stop);
            std::thread::spawn(move || {
                let exit_status = child.wait().ok();
                probe_stop_wait.store(true, Ordering::SeqCst);
                let exit_code = exit_status.and_then(|s| s.code());
                let user_stopped = svc_arc.stop_flag.load(Ordering::SeqCst);
                let ok_exit = exit_status.map(|s| s.success()).unwrap_or(false);

                if let Ok(mut p) = svc_arc.process.lock() {
                    *p = None;
                }

                let snapshot = {
                    let Ok(mut info) = svc_arc.info.lock() else {
                        return;
                    };
                    info.pid = None;
                    info.exit_code = exit_code;
                    if user_stopped || ok_exit {
                        info.status = ServiceStatus::Stopped;
                        info.health = HealthStatus::Unknown;
                    } else {
                        info.status = ServiceStatus::Failed;
                        info.health = HealthStatus::Failing;
                        info.last_error = Some(format!(
                            "服务异常退出 (exit {})",
                            exit_code
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "signal".into())
                        ));
                    }
                    info.clone()
                };

                if !user_stopped && !ok_exit {
                    let tail = svc_arc
                        .logs
                        .lock()
                        .map(|logs| {
                            logs.iter()
                                .rev()
                                .take(10)
                                .rev()
                                .map(|e| e.line.as_str())
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    diag.record_nonzero_exit(
                        Some(&pid_owned),
                        "service",
                        Some(&sid_owned),
                        &sname,
                        exit_code,
                        &tail,
                    );
                }

                events.emit(KernelEvent::ServiceStatusChanged {
                    project_id: pid_owned,
                    service: Box::new(snapshot),
                });
            });
        }

        Ok(snapshot)
    }

    pub fn stop(&self, project_id: &str, service_id: &str) -> KernelResult<ServiceInfo> {
        let svc = {
            let guard = self
                .services
                .lock()
                .map_err(|_| KernelError::Internal("services lock poisoned".into()))?;
            guard
                .get(&(project_id.to_string(), service_id.to_string()))
                .cloned()
                .ok_or_else(|| KernelError::NotFound(format!("未找到服务：{service_id}")))?
        };

        self.stop_managed_service(&svc)
    }

    pub fn restart(
        &self,
        project_id: &str,
        project_root: &Path,
        service_id: &str,
    ) -> KernelResult<ServiceInfo> {
        let _ = self.stop(project_id, service_id);
        std::thread::sleep(Duration::from_millis(250));
        self.start(project_id, project_root, service_id)
    }

    pub fn start_all(
        &self,
        project_id: &str,
        project_root: &Path,
    ) -> KernelResult<Vec<ServiceInfo>> {
        let current = self.list(project_id, project_root);
        let runnable: Vec<ServiceDefinition> = current
            .into_iter()
            .map(|s| s.definition)
            .filter(|d| d.kind != "build")
            .collect();

        let order = topo_sort_services(&runnable);
        let mut results = Vec::new();
        for sid in order {
            let started = self.start(project_id, project_root, &sid)?;
            // If other services depend on this service and it has a health probe, wait briefly for Passing
            let is_dep = runnable.iter().any(|d| d.depends_on.iter().any(|dep| dep == &sid));
            if is_dep && started.definition.health_probe.is_some() {
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    if let Some(info) = self.get_info(project_id, &sid) {
                        if info.health == HealthStatus::Passing
                            || info.status == ServiceStatus::Failed
                            || info.status == ServiceStatus::Stopped
                        {
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            if let Some(latest) = self.get_info(project_id, &sid) {
                results.push(latest);
            } else {
                results.push(started);
            }
        }
        Ok(results)
    }

    pub fn stop_all(&self, project_id: &str) -> KernelResult<Vec<ServiceInfo>> {
        let matching: Vec<Arc<ManagedService>> = {
            let guard = self
                .services
                .lock()
                .map_err(|_| KernelError::Internal("services lock poisoned".into()))?;
            guard
                .iter()
                .filter(|((pid, _), _)| pid == project_id)
                .map(|(_, svc)| Arc::clone(svc))
                .collect()
        };

        let defs: Vec<ServiceDefinition> = matching
            .iter()
            .map(|s| s.snapshot_info().definition)
            .collect();
        let mut order = topo_sort_services(&defs);
        order.reverse();

        let mut by_id: HashMap<String, Arc<ManagedService>> = matching
            .into_iter()
            .map(|s| (s.snapshot_info().definition.id, s))
            .collect();

        let mut results = Vec::new();
        for sid in order {
            if let Some(svc) = by_id.remove(&sid) {
                if let Ok(info) = self.stop_managed_service(&svc) {
                    results.push(info);
                }
            }
        }
        Ok(results)
    }

    pub fn logs(
        &self,
        project_id: &str,
        service_id: &str,
        tail_lines: usize,
    ) -> KernelResult<Vec<ServiceLogEntry>> {
        let svc = {
            let guard = self
                .services
                .lock()
                .map_err(|_| KernelError::Internal("services lock poisoned".into()))?;
            guard
                .get(&(project_id.to_string(), service_id.to_string()))
                .cloned()
                .ok_or_else(|| KernelError::NotFound(format!("未找到服务：{service_id}")))?
        };
        let logs = svc
            .logs
            .lock()
            .map_err(|_| KernelError::Internal("service logs lock poisoned".into()))?;
        let cap = if tail_lines == 0 {
            200
        } else {
            tail_lines.min(MAX_LOG_LINES_PER_SERVICE)
        };
        let start = logs.len().saturating_sub(cap);
        Ok(logs.iter().skip(start).cloned().collect())
    }

    pub fn get_info(&self, project_id: &str, service_id: &str) -> Option<ServiceInfo> {
        self.services
            .lock()
            .ok()
            .and_then(|g| g.get(&(project_id.to_string(), service_id.to_string())).cloned())
            .map(|s| s.snapshot_info())
    }

    pub fn list_all_managed(&self) -> Vec<ServiceInfo> {
        let Ok(guard) = self.services.lock() else {
            return Vec::new();
        };
        guard.values().map(|s| s.snapshot_info()).collect()
    }

    pub fn shutdown(&self) {
        let all: Vec<Arc<ManagedService>> = {
            let Ok(guard) = self.services.lock() else {
                return;
            };
            guard.values().cloned().collect()
        };
        for svc in all {
            let _ = self.stop_managed_service(&svc);
        }
    }

    fn stop_managed_service(&self, svc: &Arc<ManagedService>) -> KernelResult<ServiceInfo> {
        svc.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut pg) = svc.probe_stop.lock() {
            if let Some(flag) = pg.take() {
                flag.store(true, Ordering::SeqCst);
            }
        }

        let (project_id, def) = {
            let mut info = svc
                .info
                .lock()
                .map_err(|_| KernelError::Internal("service info lock poisoned".into()))?;
            if info.status == ServiceStatus::Stopped {
                return Ok(info.clone());
            }
            info.status = ServiceStatus::Stopping;
            (info.project_id.clone(), info.definition.clone())
        };

        let proc_handle = svc.process.lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = proc_handle {
            handle.terminate();
        }

        // If this was a Docker Compose service, also ask docker compose to stop the container cleanly
        if def.source.contains("compose") && def.command == "docker" {
            if let Some(HealthProbe::Docker {
                service,
                compose_file,
            }) = &def.health_probe
            {
                let mut stop_cmd = Command::new("docker");
                stop_cmd
                    .args(["compose", "-f", compose_file, "stop", service])
                    .current_dir(&def.cwd)
                    .env("PATH", platform::resolved_user_path())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                platform::configure_command_for_process_tree(&mut stop_cmd);
                let _ = stop_cmd.status();
            }
        }

        let snapshot = {
            let mut info = svc
                .info
                .lock()
                .map_err(|_| KernelError::Internal("service info lock poisoned".into()))?;
            info.status = ServiceStatus::Stopped;
            info.health = HealthStatus::Unknown;
            info.pid = None;
            info.clone()
        };
        self.events.emit(KernelEvent::ServiceStatusChanged {
            project_id,
            service: Box::new(snapshot.clone()),
        });
        Ok(snapshot)
    }
}

fn spawn_log_pump<R: Read + Send + 'static>(
    pipe: R,
    stream: OutputStream,
    project_id: String,
    service_id: String,
    logs: Arc<Mutex<VecDeque<ServiceLogEntry>>>,
    events: EventBus,
    diagnostics: Arc<DiagnosticsStore>,
) {
    std::thread::spawn(move || {
        let reader = BufReader::new(pipe);
        for line_res in reader.lines() {
            let Ok(line) = line_res else {
                break;
            };
            let ts = Utc::now().to_rfc3339();
            if let Ok(mut buf) = logs.lock() {
                buf.push_back(ServiceLogEntry {
                    service_id: service_id.clone(),
                    stream,
                    line: line.clone(),
                    timestamp: ts.clone(),
                });
                while buf.len() > MAX_LOG_LINES_PER_SERVICE {
                    buf.pop_front();
                }
            }
            diagnostics.ingest_line(Some(&project_id), "service", Some(&service_id), &line);
            events.emit(KernelEvent::ServiceLog {
                project_id: project_id.clone(),
                service_id: service_id.clone(),
                stream,
                line,
                timestamp: ts,
            });
        }
    });
}

// ============================================================================
// Health Probes (TCP / HTTP / Docker)
// ============================================================================

pub fn run_health_probe(probe: &HealthProbe) -> bool {
    match probe {
        HealthProbe::Tcp { host, port } => {
            let target = format!("{host}:{port}");
            let Ok(addrs) = target.to_socket_addrs() else {
                return false;
            };
            for addr in addrs {
                if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(450)) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return true;
                }
            }
            false
        }
        HealthProbe::Http { url } => probe_http_2xx(url),
        HealthProbe::Docker {
            service,
            compose_file,
        } => {
            let mut cmd = Command::new("docker");
            cmd.args([
                "compose",
                "-f",
                compose_file,
                "ps",
                "--status",
                "running",
                "--services",
            ])
            .env("PATH", platform::resolved_user_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
            platform::configure_command_for_process_tree(&mut cmd);
            cmd.output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .any(|l| l.trim() == service)
                })
                .unwrap_or(false)
        }
    }
}

fn probe_http_2xx(url: &str) -> bool {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .unwrap_or(trimmed);
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let addr_str = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    let Ok(mut addrs) = addr_str.to_socket_addrs() else {
        return false;
    };
    let Some(addr): Option<SocketAddr> = addrs.next() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(800)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\nUser-Agent: KovaProbe/1.0\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    let status_code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok());
    matches!(status_code, Some(200..=299))
}

// ============================================================================
// Cross-Platform Port Inspection & Process Termination
// ============================================================================

pub fn inspect_port(port: u16) -> KernelResult<Vec<PortOwnerInfo>> {
    if port == 0 {
        return Ok(Vec::new());
    }

    #[cfg(unix)]
    {
        // Primary: lsof (available on macOS and most Linux dev hosts)
        if let Some(lsof) = platform::find_executable_in_path("lsof") {
            let mut cmd = Command::new(lsof);
            cmd.args([
                "-nP",
                &format!("-iTCP:{port}"),
                "-sTCP:LISTEN",
                "-F",
                "pcnLu",
            ])
            .env("PATH", platform::resolved_user_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
            platform::configure_command_for_process_tree(&mut cmd);
            if let Ok(out) = cmd.output() {
                let text = String::from_utf8_lossy(&out.stdout);
                let parsed = parse_lsof_field_output(&text, port);
                if !parsed.is_empty() || out.status.success() {
                    return Ok(parsed);
                }
            }
        }

        // Linux fallback: ss -tlnp
        #[cfg(target_os = "linux")]
        if let Some(ss) = platform::find_executable_in_path("ss") {
            let mut cmd = Command::new(ss);
            cmd.args(["-tlnp", &format!("sport = :{port}")])
                .env("PATH", platform::resolved_user_path())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            platform::configure_command_for_process_tree(&mut cmd);
            if let Ok(out) = cmd.output() {
                let text = String::from_utf8_lossy(&out.stdout);
                return Ok(parse_ss_output(&text, port));
            }
        }

        Ok(Vec::new())
    }

    #[cfg(windows)]
    {
        let mut cmd = Command::new("netstat");
        cmd.args(["-ano", "-p", "tcp"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        platform::configure_command_for_process_tree(&mut cmd);
        let Ok(out) = cmd.output() else {
            return Ok(Vec::new());
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut pids = HashSet::new();
        let mut results = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 5 && cols[0].eq_ignore_ascii_case("TCP") && cols[3].eq_ignore_ascii_case("LISTENING") {
                if let Some(p_str) = cols[1].rsplit(':').next() {
                    if p_str.parse::<u16>().ok() == Some(port) {
                        if let Ok(pid) = cols[4].parse::<u32>() {
                            if pids.insert(pid) {
                                results.push(PortOwnerInfo {
                                    port,
                                    pid,
                                    process_name: lookup_windows_process_name(pid)
                                        .unwrap_or_else(|| format!("PID {pid}")),
                                    user: None,
                                    address: Some(cols[1].to_string()),
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(results)
    }

    #[cfg(not(any(unix, windows)))]
    {
        Ok(Vec::new())
    }
}

#[cfg(unix)]
fn parse_lsof_field_output(text: &str, port: u16) -> Vec<PortOwnerInfo> {
    let mut owners = Vec::new();
    let mut seen_pids = HashSet::new();
    let mut cur_pid: Option<u32> = None;
    let mut cur_cmd: Option<String> = None;
    let mut cur_user: Option<String> = None;
    let mut cur_addr: Option<String> = None;

    let flush = |pid: Option<u32>,
                 cmd: Option<String>,
                 user: Option<String>,
                 addr: Option<String>,
                 seen: &mut HashSet<u32>,
                 out: &mut Vec<PortOwnerInfo>| {
        if let Some(p) = pid {
            if seen.insert(p) {
                out.push(PortOwnerInfo {
                    port,
                    pid: p,
                    process_name: cmd.unwrap_or_else(|| format!("pid-{p}")),
                    user,
                    address: addr,
                });
            }
        }
    };

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let tag = line.as_bytes()[0] as char;
        let val = &line[1..];
        match tag {
            'p' => {
                flush(
                    cur_pid.take(),
                    cur_cmd.take(),
                    cur_user.take(),
                    cur_addr.take(),
                    &mut seen_pids,
                    &mut owners,
                );
                cur_pid = val.parse().ok();
            }
            'c' => cur_cmd = Some(val.to_string()),
            'L' | 'u' if cur_user.is_none() => cur_user = Some(val.to_string()),
            'n' => cur_addr = Some(val.to_string()),
            _ => {}
        }
    }
    flush(cur_pid, cur_cmd, cur_user, cur_addr, &mut seen_pids, &mut owners);
    owners
}

#[cfg(target_os = "linux")]
fn parse_ss_output(text: &str, port: u16) -> Vec<PortOwnerInfo> {
    static SS_RE: OnceLock<Regex> = OnceLock::new();
    let re = SS_RE.get_or_init(|| Regex::new(r#"\(\("([^"]+)",pid=(\d+)"#).unwrap());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for caps in re.captures_iter(text) {
        if let Ok(pid) = caps[2].parse::<u32>() {
            if seen.insert(pid) {
                out.push(PortOwnerInfo {
                    port,
                    pid,
                    process_name: caps[1].to_string(),
                    user: None,
                    address: Some(format!("*:{port}")),
                });
            }
        }
    }
    out
}

#[cfg(windows)]
fn lookup_windows_process_name(pid: u32) -> Option<String> {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    platform::configure_command_for_process_tree(&mut cmd);
    let out = cmd.output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_string();
    let first_col = line.split(',').next()?.trim_matches('"');
    if first_col.is_empty() || first_col.starts_with("INFO:") {
        None
    } else {
        Some(first_col.to_string())
    }
}

/// Terminates a single OS process owning a conflicting port (called only after user confirmation).
pub fn kill_port_owner(pid: u32) -> KernelResult<bool> {
    if pid == 0 || pid == 1 || pid == std::process::id() {
        return Err(KernelError::InvalidInput(format!(
            "拒绝终止受保护进程 PID {pid}"
        )));
    }

    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            return Err(KernelError::Execution(format!(
                "无法结束进程 PID {pid}：{err}"
            )));
        }
        std::thread::sleep(Duration::from_millis(300));
        // If still alive, escalate to SIGKILL
        let alive = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
        if alive {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        Ok(true)
    }

    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::configure_command_for_process_tree(&mut cmd);
        let out = cmd
            .output()
            .map_err(|e| KernelError::Execution(format!("无法调用 taskkill：{e}")))?;
        if !out.status.success() {
            return Err(KernelError::Execution(format!(
                "结束进程 PID {pid} 失败：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(true)
    }

    #[cfg(not(any(unix, windows)))]
    {
        Err(KernelError::Execution("当前平台不支持终止端口进程".into()))
    }
}

// ============================================================================
// Passive Read-Only DNA Service Discovery (Zero Script Execution!)
// ============================================================================

pub fn discover_project_services(project_root: &Path) -> Vec<ServiceDefinition> {
    let mut services = Vec::new();
    let mut seen_ids = HashSet::new();

    // 0. Optional explicit `kova.services.json`
    discover_custom_manifest(project_root, &mut services, &mut seen_ids);

    // 1. Root directory manifests
    discover_dir_services(project_root, None, &mut services, &mut seen_ids);

    // 2. Common monorepo 1-level subdirectories (strictly bounded, read-only)
    const SUBDIRS: &[&str] = &["frontend", "web", "client", "backend", "server", "api", "app"];
    for sub in SUBDIRS {
        let sub_path = project_root.join(sub);
        if sub_path.is_dir() {
            discover_dir_services(&sub_path, Some(sub), &mut services, &mut seen_ids);
        }
    }

    services
}

fn push_unique(
    list: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
    def: ServiceDefinition,
) {
    if seen.insert(def.id.clone()) {
        list.push(def);
    }
}

fn discover_custom_manifest(
    root: &Path,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let manifest_path = root.join("kova.services.json");
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<JsonValue>(&raw) else {
        return;
    };
    let arr = val
        .get("services")
        .and_then(|v| v.as_array())
        .or_else(|| val.as_array());
    let Some(items) = arr else {
        return;
    };
    for item in items {
        if let Ok(mut def) = serde_json::from_value::<ServiceDefinition>(item.clone()) {
            if def.cwd.trim().is_empty() {
                def.cwd = root.to_string_lossy().into_owned();
            } else {
                let p = Path::new(&def.cwd);
                if p.is_relative() {
                    def.cwd = root.join(p).to_string_lossy().into_owned();
                }
            }
            if def.source.trim().is_empty() {
                def.source = "kova.services.json".into();
            }
            push_unique(out, seen, def);
        }
    }
}

fn discover_dir_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    discover_node_services(dir, prefix, out, seen);
    discover_rust_services(dir, prefix, out, seen);
    discover_python_services(dir, prefix, out, seen);
    discover_java_services(dir, prefix, out, seen);
    discover_go_services(dir, prefix, out, seen);
    discover_docker_services(dir, prefix, out, seen);
}

fn discover_node_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let pkg_path = dir.join("package.json");
    let Ok(raw) = fs::read_to_string(&pkg_path) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<JsonValue>(&raw) else {
        return;
    };
    let Some(scripts) = json.get("scripts").and_then(|v| v.as_object()) else {
        return;
    };

    let pm = if dir.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if dir.join("yarn.lock").is_file() {
        "yarn"
    } else if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
        "bun"
    } else {
        "npm"
    };

    let pkg_name = json
        .get("name")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| prefix.unwrap_or("node").to_string());

    let priority_scripts = [
        "dev",
        "start",
        "serve",
        "preview",
        "server",
        "api",
        "build",
        "test",
    ];
    let mut keys: Vec<String> = Vec::new();
    for k in priority_scripts {
        if scripts.contains_key(k) {
            keys.push(k.to_string());
        }
    }
    for k in scripts.keys() {
        if (k.starts_with("dev:") || k.starts_with("start:") || k.starts_with("serve:"))
            && !keys.contains(k)
        {
            keys.push(k.clone());
        }
    }

    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();

    for script_name in keys {
        let cmd_text = scripts
            .get(&script_name)
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let is_build_or_test = matches!(script_name.as_str(), "build" | "test");
        let kind = if is_build_or_test {
            "build"
        } else if cmd_text.contains("vite")
            || cmd_text.contains("next")
            || cmd_text.contains("nuxt")
            || cmd_text.contains("webpack")
            || cmd_text.contains("astro")
            || prefix == Some("frontend")
            || prefix == Some("web")
            || prefix == Some("client")
        {
            "frontend"
        } else {
            "backend"
        };

        let ports = if is_build_or_test {
            Vec::new()
        } else {
            infer_port_from_script(cmd_text)
        };
        let health_probe = ports.first().map(|&p| HealthProbe::Tcp {
            host: "127.0.0.1".into(),
            port: p,
        });

        let args = if pm == "yarn" {
            vec![script_name.clone()]
        } else {
            vec!["run".into(), script_name.clone()]
        };

        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("node:{id_prefix}{script_name}"),
                name: format!("{pkg_name} ({script_name})"),
                kind: kind.to_string(),
                source: match prefix {
                    Some(p) => format!("{p}/package.json"),
                    None => "package.json".into(),
                },
                command: pm.to_string(),
                args,
                cwd: cwd.clone(),
                ports,
                depends_on: Vec::new(),
                health_probe,
                env: HashMap::new(),
                description: format!("{pm} run {script_name} — {cmd_text}"),
            },
        );
    }
}

fn infer_port_from_script(script: &str) -> Vec<u16> {
    static PORT_RE: OnceLock<Regex> = OnceLock::new();
    let re = PORT_RE.get_or_init(|| {
        Regex::new(r"(?:--port(?:=|\s+)|-p\s+|PORT=)(\d{2,5})").unwrap()
    });
    if let Some(caps) = re.captures(script) {
        if let Ok(p) = caps[1].parse::<u16>() {
            if p > 0 {
                return vec![p];
            }
        }
    }
    let lower = script.to_lowercase();
    if lower.contains("vite") && !lower.contains("build") {
        if lower.contains("preview") {
            return vec![4173];
        }
        return vec![5173];
    }
    if lower.contains("next dev") || lower.contains("next start") || lower.contains("react-scripts start") {
        return vec![3000];
    }
    Vec::new()
}

fn discover_rust_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let cargo_path = dir.join("Cargo.toml");
    let Ok(raw) = fs::read_to_string(&cargo_path) else {
        return;
    };
    let Ok(doc) = raw.parse::<toml::Value>() else {
        return;
    };
    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();

    // Workspace members
    if let Some(members) = doc
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
    {
        for member in members {
            let Some(rel) = member.as_str() else {
                continue;
            };
            if rel.contains('*') {
                continue;
            }
            let member_dir = dir.join(rel);
            let member_toml = member_dir.join("Cargo.toml");
            let Ok(mraw) = fs::read_to_string(&member_toml) else {
                continue;
            };
            let Ok(mdoc) = mraw.parse::<toml::Value>() else {
                continue;
            };
            let has_bin = member_dir.join("src/main.rs").is_file()
                || mdoc.get("bin").and_then(|b| b.as_array()).is_some_and(|a| !a.is_empty());
            if !has_bin {
                continue;
            }
            let pkg_name = mdoc
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or(rel);
            push_unique(
                out,
                seen,
                ServiceDefinition {
                    id: format!("cargo:{id_prefix}{pkg_name}"),
                    name: format!("Cargo: {pkg_name}"),
                    kind: "backend".into(),
                    source: format!("{rel}/Cargo.toml"),
                    command: "cargo".into(),
                    args: vec!["run".into(), "-p".into(), pkg_name.to_string()],
                    cwd: cwd.clone(),
                    ports: Vec::new(),
                    depends_on: Vec::new(),
                    health_probe: None,
                    env: HashMap::new(),
                    description: format!("运行 Rust Workspace 二进制 crate `{pkg_name}`"),
                },
            );
        }
    }

    // Single crate binary
    if let Some(pkg) = doc.get("package") {
        let has_bin = dir.join("src/main.rs").is_file()
            || doc.get("bin").and_then(|b| b.as_array()).is_some_and(|a| !a.is_empty());
        if has_bin {
            let pkg_name = pkg
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("app");
            push_unique(
                out,
                seen,
                ServiceDefinition {
                    id: format!("cargo:{id_prefix}{pkg_name}"),
                    name: format!("Cargo: {pkg_name}"),
                    kind: "backend".into(),
                    source: match prefix {
                        Some(p) => format!("{p}/Cargo.toml"),
                        None => "Cargo.toml".into(),
                    },
                    command: "cargo".into(),
                    args: vec!["run".into()],
                    cwd,
                    ports: Vec::new(),
                    depends_on: Vec::new(),
                    health_probe: None,
                    env: HashMap::new(),
                    description: format!("运行 Rust 可执行目标 `{pkg_name}`"),
                },
            );
        }
    }
}

fn discover_python_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();
    let py_bin = if cfg!(windows) { "python" } else { "python3" };

    if dir.join("manage.py").is_file() {
        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("python:{id_prefix}django"),
                name: "Django Server".into(),
                kind: "backend".into(),
                source: "manage.py".into(),
                command: py_bin.into(),
                args: vec!["manage.py".into(), "runserver".into(), "127.0.0.1:8000".into()],
                cwd: cwd.clone(),
                ports: vec![8000],
                depends_on: Vec::new(),
                health_probe: Some(HealthProbe::Tcp {
                    host: "127.0.0.1".into(),
                    port: 8000,
                }),
                env: HashMap::new(),
                description: "Django 开发服务器 (127.0.0.1:8000)".into(),
            },
        );
    }

    let pyproject = dir.join("pyproject.toml");
    if let Ok(raw) = fs::read_to_string(&pyproject) {
        let lower = raw.to_lowercase();
        if lower.contains("uvicorn") || lower.contains("fastapi") {
            let app_target = if dir.join("app/main.py").is_file() {
                "app.main:app"
            } else {
                "main:app"
            };
            push_unique(
                out,
                seen,
                ServiceDefinition {
                    id: format!("python:{id_prefix}uvicorn"),
                    name: "FastAPI / Uvicorn".into(),
                    kind: "backend".into(),
                    source: "pyproject.toml".into(),
                    command: py_bin.into(),
                    args: vec![
                        "-m".into(),
                        "uvicorn".into(),
                        app_target.into(),
                        "--reload".into(),
                        "--port".into(),
                        "8000".into(),
                    ],
                    cwd: cwd.clone(),
                    ports: vec![8000],
                    depends_on: Vec::new(),
                    health_probe: Some(HealthProbe::Tcp {
                        host: "127.0.0.1".into(),
                        port: 8000,
                    }),
                    env: HashMap::new(),
                    description: format!("启动 Uvicorn ASGI 服务 ({app_target})"),
                },
            );
        } else if lower.contains("flask") {
            push_unique(
                out,
                seen,
                ServiceDefinition {
                    id: format!("python:{id_prefix}flask"),
                    name: "Flask Server".into(),
                    kind: "backend".into(),
                    source: "pyproject.toml".into(),
                    command: py_bin.into(),
                    args: vec!["-m".into(), "flask".into(), "run".into()],
                    cwd,
                    ports: vec![5000],
                    depends_on: Vec::new(),
                    health_probe: Some(HealthProbe::Tcp {
                        host: "127.0.0.1".into(),
                        port: 5000,
                    }),
                    env: HashMap::new(),
                    description: "启动 Flask 开发服务器 (port 5000)".into(),
                },
            );
        }
    }
}

fn discover_java_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();

    let pom = dir.join("pom.xml");
    if let Ok(raw) = fs::read_to_string(&pom) {
        let is_spring = raw.contains("spring-boot");
        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("java:{id_prefix}maven"),
                name: if is_spring {
                    "Spring Boot (Maven)".into()
                } else {
                    "Maven Exec".into()
                },
                kind: "backend".into(),
                source: "pom.xml".into(),
                command: "mvn".into(),
                args: if is_spring {
                    vec!["spring-boot:run".into()]
                } else {
                    vec!["exec:java".into()]
                },
                cwd: cwd.clone(),
                ports: if is_spring { vec![8080] } else { Vec::new() },
                depends_on: Vec::new(),
                health_probe: is_spring.then(|| HealthProbe::Tcp {
                    host: "127.0.0.1".into(),
                    port: 8080,
                }),
                env: HashMap::new(),
                description: "从 pom.xml 自动识别的 Maven 服务".into(),
            },
        );
    }

    let gradle = if dir.join("build.gradle.kts").is_file() {
        Some("build.gradle.kts")
    } else if dir.join("build.gradle").is_file() {
        Some("build.gradle")
    } else {
        None
    };
    if let Some(gfile) = gradle {
        let raw = fs::read_to_string(dir.join(gfile)).unwrap_or_default();
        let is_spring = raw.contains("spring-boot") || raw.contains("org.springframework.boot");
        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("java:{id_prefix}gradle"),
                name: if is_spring {
                    "Spring Boot (Gradle)".into()
                } else {
                    "Gradle Run".into()
                },
                kind: "backend".into(),
                source: gfile.into(),
                command: "gradle".into(),
                args: vec![if is_spring { "bootRun" } else { "run" }.into()],
                cwd,
                ports: if is_spring { vec![8080] } else { Vec::new() },
                depends_on: Vec::new(),
                health_probe: is_spring.then(|| HealthProbe::Tcp {
                    host: "127.0.0.1".into(),
                    port: 8080,
                }),
                env: HashMap::new(),
                description: format!("从 {gfile} 自动识别的 Gradle 服务"),
            },
        );
    }
}

fn discover_go_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    if !dir.join("go.mod").is_file() {
        return;
    }
    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();

    if dir.join("main.go").is_file() {
        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("go:{id_prefix}main"),
                name: "Go Service (main.go)".into(),
                kind: "backend".into(),
                source: "go.mod".into(),
                command: "go".into(),
                args: vec!["run".into(), ".".into()],
                cwd: cwd.clone(),
                ports: Vec::new(),
                depends_on: Vec::new(),
                health_probe: None,
                env: HashMap::new(),
                description: "运行根目录 Go 服务 (go run .)".into(),
            },
        );
    }

    let cmd_dir = dir.join("cmd");
    if let Ok(entries) = fs::read_dir(&cmd_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                push_unique(
                    out,
                    seen,
                    ServiceDefinition {
                        id: format!("go:{id_prefix}cmd:{name}"),
                        name: format!("Go: cmd/{name}"),
                        kind: "backend".into(),
                        source: "go.mod".into(),
                        command: "go".into(),
                        args: vec!["run".into(), format!("./cmd/{name}")],
                        cwd: cwd.clone(),
                        ports: Vec::new(),
                        depends_on: Vec::new(),
                        health_probe: None,
                        env: HashMap::new(),
                        description: format!("运行 Go 子命令服务 ./cmd/{name}"),
                    },
                );
            }
        }
    }
}

fn discover_docker_services(
    dir: &Path,
    prefix: Option<&str>,
    out: &mut Vec<ServiceDefinition>,
    seen: &mut HashSet<String>,
) {
    let cwd = dir.to_string_lossy().into_owned();
    let id_prefix = prefix.map(|p| format!("{p}:")).unwrap_or_default();
    let compose_candidates = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yaml",
        "docker-compose.yml",
    ];

    let mut found_compose = false;
    for filename in compose_candidates {
        let p = dir.join(filename);
        if !p.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(yaml) = serde_yaml::from_str::<serde_yaml::Value>(&raw) else {
            continue;
        };
        let Some(services_map) = yaml.get("services").and_then(|s| s.as_mapping()) else {
            continue;
        };
        found_compose = true;

        for (k, v) in services_map {
            let Some(svc_name) = k.as_str() else {
                continue;
            };
            let image = v
                .get("image")
                .and_then(|i| i.as_str())
                .unwrap_or("")
                .to_lowercase();
            let lower_name = svc_name.to_lowercase();
            let kind = if image.contains("postgres")
                || image.contains("mysql")
                || image.contains("mariadb")
                || image.contains("mongo")
                || image.contains("redis")
                || image.contains("clickhouse")
                || image.contains("minio")
                || lower_name.contains("db")
                || lower_name.contains("postgres")
                || lower_name.contains("redis")
                || lower_name.contains("mysql")
            {
                "database"
            } else {
                "docker"
            };

            let ports = parse_compose_ports(v.get("ports"));
            let depends_on = parse_compose_depends_on(v.get("depends_on"), &id_prefix);
            let health_probe = if let Some(&host_port) = ports.first() {
                Some(HealthProbe::Tcp {
                    host: "127.0.0.1".into(),
                    port: host_port,
                })
            } else {
                Some(HealthProbe::Docker {
                    service: svc_name.to_string(),
                    compose_file: filename.to_string(),
                })
            };

            push_unique(
                out,
                seen,
                ServiceDefinition {
                    id: format!("docker:{id_prefix}{svc_name}"),
                    name: format!("Docker: {svc_name}"),
                    kind: kind.into(),
                    source: match prefix {
                        Some(pr) => format!("{pr}/{filename}"),
                        None => filename.into(),
                    },
                    command: "docker".into(),
                    args: vec![
                        "compose".into(),
                        "-f".into(),
                        filename.into(),
                        "up".into(),
                        "--no-deps".into(),
                        svc_name.into(),
                    ],
                    cwd: cwd.clone(),
                    ports,
                    depends_on,
                    health_probe,
                    env: HashMap::new(),
                    description: if image.is_empty() {
                        format!("Docker Compose 服务 ({filename})")
                    } else {
                        format!("镜像 {image} ({filename})")
                    },
                },
            );
        }
        break;
    }

    if !found_compose && dir.join("Dockerfile").is_file() {
        let tag_base = dir
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase().replace(' ', "-"))
            .unwrap_or_else(|| "kova-app".into());
        push_unique(
            out,
            seen,
            ServiceDefinition {
                id: format!("docker:{id_prefix}dockerfile-build"),
                name: "Docker Image Build".into(),
                kind: "build".into(),
                source: "Dockerfile".into(),
                command: "docker".into(),
                args: vec!["build".into(), "-t".into(), format!("{tag_base}:dev"), ".".into()],
                cwd,
                ports: Vec::new(),
                depends_on: Vec::new(),
                health_probe: None,
                env: HashMap::new(),
                description: "从 Dockerfile 构建本地镜像（仅按需触发，不会自动执行）".into(),
            },
        );
    }
}

fn parse_compose_ports(val: Option<&serde_yaml::Value>) -> Vec<u16> {
    let Some(seq) = val.and_then(|v| v.as_sequence()) else {
        return Vec::new();
    };
    let mut ports = Vec::new();
    for item in seq {
        if let Some(s) = item.as_str() {
            // Formats: "8080:80", "127.0.0.1:5432:5432/tcp", "8080"
            let clean = s.split('/').next().unwrap_or(s);
            let parts: Vec<&str> = clean.split(':').collect();
            let host_str = match parts.len() {
                1 => parts[0],
                2 => parts[0],
                3 => parts[1],
                _ => "",
            };
            if let Ok(p) = host_str.trim().parse::<u16>() {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            }
        } else if let Some(n) = item.as_u64() {
            if let Ok(p) = u16::try_from(n) {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            }
        } else if let Some(map) = item.as_mapping() {
            if let Some(published) = map.get(serde_yaml::Value::String("published".into())) {
                let p_opt = published
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .or_else(|| published.as_str().and_then(|s| s.parse::<u16>().ok()));
                if let Some(p) = p_opt {
                    if p > 0 && !ports.contains(&p) {
                        ports.push(p);
                    }
                }
            }
        }
    }
    ports
}

fn parse_compose_depends_on(val: Option<&serde_yaml::Value>, id_prefix: &str) -> Vec<String> {
    let mut deps = Vec::new();
    if let Some(seq) = val.and_then(|v| v.as_sequence()) {
        for item in seq {
            if let Some(name) = item.as_str() {
                deps.push(format!("docker:{id_prefix}{name}"));
            }
        }
    } else if let Some(map) = val.and_then(|v| v.as_mapping()) {
        for (k, _) in map {
            if let Some(name) = k.as_str() {
                deps.push(format!("docker:{id_prefix}{name}"));
            }
        }
    }
    deps
}

pub fn topo_sort_services(defs: &[ServiceDefinition]) -> Vec<String> {
    let valid: HashSet<&str> = defs.iter().map(|d| d.id.as_str()).collect();
    let mut in_deg: HashMap<&str, usize> = HashMap::new();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();

    for d in defs {
        in_deg.entry(d.id.as_str()).or_insert(0);
        for dep in &d.depends_on {
            if valid.contains(dep.as_str()) && dep.as_str() != d.id.as_str() {
                *in_deg.entry(d.id.as_str()).or_insert(0) += 1;
                dependents
                    .entry(dep.as_str())
                    .or_default()
                    .push(d.id.as_str());
            }
        }
    }

    let mut queue: VecDeque<&str> = defs
        .iter()
        .filter(|d| in_deg.get(d.id.as_str()).copied().unwrap_or(0) == 0)
        .map(|d| d.id.as_str())
        .collect();
    let mut out = Vec::with_capacity(defs.len());

    while let Some(id) = queue.pop_front() {
        out.push(id.to_string());
        if let Some(children) = dependents.get(id) {
            for &child in children {
                if let Some(deg) = in_deg.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(child);
                    }
                }
            }
        }
    }

    // Append any remaining nodes gracefully in case of cyclic dependencies
    for d in defs {
        if !out.contains(&d.id) {
            out.push(d.id.clone());
        }
    }
    out
}
