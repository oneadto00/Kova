use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kova_protocol::dag::{
    DependencyCondition, HealthProbe, HealthState, ServiceRuntimeStatus, ServiceSpec, ServiceState,
};
use kova_protocol::rpc::RpcError;
use kova_protocol::security::RiskLevel;
use kova_protocol::telemetry::{
    DiagnosticSeverity, KernelEvent, LogLevel, RemediationAction, RemediationPlan, RemediationTier,
    RemediationVerifyAction,
};
use regex::Regex;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;

use crate::dag::graph::{reverse_topological_layers, topological_layers};
use crate::platform::now_ms;
use crate::platform::port::check_port_owner;
use crate::platform::process::{spawn_managed_process, terminate_process_tree, ManagedProcess};
use crate::security::SecurityEngine;
use crate::storage::KernelStorage;
use crate::telemetry::TelemetryEngine;

struct RunningService {
    spec: ServiceSpec,
    pid: u32,
    pgid_or_job: i64,
    started_at: u64,
    log_matched: Arc<std::sync::atomic::AtomicBool>,
    log_tasks: Vec<tokio::task::JoinHandle<()>>,
    child: Arc<tokio::sync::Mutex<ManagedProcess>>,
}

/// Manages long-running `Service` nodes across Native processes and Docker probes with DAG ordering.
pub struct ServiceManager {
    specs: Mutex<HashMap<String, ServiceSpec>>,
    statuses: Mutex<HashMap<String, ServiceRuntimeStatus>>,
    running: tokio::sync::Mutex<HashMap<String, RunningService>>,
    storage: Arc<KernelStorage>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
}

impl ServiceManager {
    pub fn new(
        storage: Arc<KernelStorage>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
    ) -> Self {
        Self {
            specs: Mutex::new(HashMap::new()),
            statuses: Mutex::new(HashMap::new()),
            running: tokio::sync::Mutex::new(HashMap::new()),
            storage,
            security,
            telemetry,
        }
    }

    pub fn register(&self, spec: ServiceSpec) -> Result<ServiceRuntimeStatus, RpcError> {
        let mut specs = self.specs.lock().unwrap();
        specs.insert(spec.id.clone(), spec.clone());

        // Validate DAG acyclicity whenever a new service spec is registered.
        let (nodes, edges) = collect_service_graph(&specs);
        if let Err(cycle) = topological_layers(&nodes, &edges) {
            specs.remove(&spec.id);
            return Err(RpcError::conflict(format!(
                "service dependency cycle detected: {}",
                cycle.join(" -> ")
            )));
        }

        let status = ServiceRuntimeStatus {
            spec_id: spec.id.clone(),
            name: spec.name.clone(),
            state: ServiceState::Stopped,
            health: HealthState::Unknown,
            pid: None,
            ports: spec.ports.clone(),
            port_conflicts: Vec::new(),
            started_at: None,
            last_error: None,
        };
        self.statuses
            .lock()
            .unwrap()
            .entry(spec.id)
            .or_insert_with(|| status.clone());
        Ok(status)
    }

    pub fn list(&self) -> Vec<ServiceRuntimeStatus> {
        let mut out: Vec<ServiceRuntimeStatus> =
            self.statuses.lock().unwrap().values().cloned().collect();
        out.sort_by(|a, b| a.spec_id.cmp(&b.spec_id));
        out
    }

    /// Starts either a specific service (plus its transitive dependencies) or all registered services
    /// in strict topological DAG order.
    pub async fn up(&self, target_id: Option<&str>) -> Result<Vec<ServiceRuntimeStatus>, RpcError> {
        let specs_snapshot: HashMap<String, ServiceSpec> = self.specs.lock().unwrap().clone();
        if specs_snapshot.is_empty() {
            return Ok(Vec::new());
        }

        let target_set: HashSet<String> = if let Some(id) = target_id {
            if !specs_snapshot.contains_key(id) {
                return Err(RpcError::not_found(format!(
                    "service `{id}` not registered"
                )));
            }
            collect_transitive_deps(id, &specs_snapshot)
        } else {
            specs_snapshot.keys().cloned().collect()
        };

        let filtered_specs: HashMap<String, ServiceSpec> = specs_snapshot
            .into_iter()
            .filter(|(k, _)| target_set.contains(k))
            .collect();

        let (nodes, edges) = collect_service_graph(&filtered_specs);
        let layers = topological_layers(&nodes, &edges).map_err(|cycle| {
            RpcError::conflict(format!(
                "service dependency cycle detected: {}",
                cycle.join(" -> ")
            ))
        })?;

        let mut started_order = Vec::new();
        for layer in layers {
            for svc_id in layer {
                if let Some(spec) = filtered_specs.get(&svc_id) {
                    // Check dependency conditions before launching `spec`.
                    for dep in &spec.dependencies {
                        self.await_dependency(&dep.from, dep.condition, Duration::from_secs(15))
                            .await?;
                    }
                    let st = self.start_single(spec).await?;
                    started_order.push(st);
                }
            }
        }

        Ok(started_order)
    }

    /// Stops either a specific service (plus dependents) or all running services in reverse DAG order.
    pub async fn down(
        &self,
        target_id: Option<&str>,
    ) -> Result<Vec<ServiceRuntimeStatus>, RpcError> {
        let specs_snapshot: HashMap<String, ServiceSpec> = self.specs.lock().unwrap().clone();
        let running_ids: HashSet<String> = self.running.lock().await.keys().cloned().collect();

        if running_ids.is_empty() {
            return Ok(Vec::new());
        }

        let target_set: HashSet<String> = if let Some(id) = target_id {
            collect_transitive_dependents(id, &specs_snapshot, &running_ids)
        } else {
            running_ids
        };

        let nodes: Vec<String> = target_set.iter().cloned().collect();
        let mut edges = Vec::new();
        for (id, spec) in &specs_snapshot {
            if target_set.contains(id) {
                for dep in &spec.dependencies {
                    if target_set.contains(&dep.from) {
                        edges.push((dep.from.clone(), id.clone()));
                    }
                }
            }
        }

        let rev_layers = reverse_topological_layers(&nodes, &edges).unwrap_or_else(|_| vec![nodes]);

        let mut stopped = Vec::new();
        for layer in rev_layers {
            for svc_id in layer {
                if let Some(st) = self.stop_single(&svc_id).await? {
                    stopped.push(st);
                }
            }
        }

        Ok(stopped)
    }

    pub async fn shutdown_all(&self) {
        let _ = self.down(None).await;
    }

    /// Actively evaluates the health probe of a service and updates its `HealthState`.
    pub async fn probe_service(&self, service_id: &str) -> Result<bool, RpcError> {
        let (probe, log_flag) = {
            let guard = self.running.lock().await;
            let Some(run) = guard.get(service_id) else {
                return Ok(false);
            };
            (run.spec.health_probe.clone(), Arc::clone(&run.log_matched))
        };

        let passed = match probe {
            None => true,
            Some(ref p) => evaluate_probe(p, &log_flag).await,
        };

        let mut st_guard = self.statuses.lock().unwrap();
        if let Some(st) = st_guard.get_mut(service_id) {
            st.health = if passed {
                HealthState::Passing
            } else {
                HealthState::Failing
            };
            let cloned = st.clone();
            drop(st_guard);
            if let Some(spec) = self.specs.lock().unwrap().get(service_id).cloned() {
                self.telemetry.event_bus.emit(
                    spec.scope,
                    KernelEvent::ServiceStateChanged { status: cloned },
                );
            }
        }
        Ok(passed)
    }

    async fn start_single(&self, spec: &ServiceSpec) -> Result<ServiceRuntimeStatus, RpcError> {
        {
            let running = self.running.lock().await;
            if running.contains_key(&spec.id) {
                if let Some(st) = self.statuses.lock().unwrap().get(&spec.id).cloned() {
                    return Ok(st);
                }
            }
        }

        // 1. Pre-flight port guard check.
        let mut conflicts = Vec::new();
        for &port in &spec.ports {
            if let Some(owner) = check_port_owner(port) {
                let rem = RemediationPlan {
                    id: format!("rem-port-{port}"),
                    tier: RemediationTier::R1,
                    risk: RiskLevel::Mutate,
                    title: format!("Release occupied TCP port {port}"),
                    description: format!(
                        "Port {port} required by service `{}` is occupied by pid={:?} ({:?}).",
                        spec.name, owner.pid, owner.process_name
                    ),
                    preview_command: owner.pid.map(|p| format!("kill -TERM -{p}")),
                    affected_resources: vec![
                        format!("port:{port}"),
                        format!("service:{}", spec.id),
                    ],
                    action: RemediationAction::KillPortOwner { port },
                    verify_action: RemediationVerifyAction::CheckPortFree { port },
                };
                self.telemetry.diagnostics.ingest_structured(
                    spec.scope.clone(),
                    DiagnosticSeverity::Error,
                    &format!("service:{}", spec.id),
                    &format!("Port {port} already in use before starting `{}`", spec.name),
                    &format!("Port {port} occupied by {:?}", owner),
                    None,
                    None,
                    None,
                    vec![rem],
                );
                conflicts.push(owner);
            }
        }

        if !conflicts.is_empty() {
            let status = ServiceRuntimeStatus {
                spec_id: spec.id.clone(),
                name: spec.name.clone(),
                state: ServiceState::Failed,
                health: HealthState::Failing,
                pid: None,
                ports: spec.ports.clone(),
                port_conflicts: conflicts.clone(),
                started_at: None,
                last_error: Some(format!(
                    "port conflict on ports {:?}",
                    conflicts.iter().map(|c| c.port).collect::<Vec<_>>()
                )),
            };
            self.update_status(&spec.scope, status.clone());
            return Err(RpcError::conflict(
                status.last_error.clone().unwrap_or_default(),
            ));
        }

        self.update_status(
            &spec.scope,
            ServiceRuntimeStatus {
                spec_id: spec.id.clone(),
                name: spec.name.clone(),
                state: ServiceState::Starting,
                health: HealthState::Unknown,
                pid: None,
                ports: spec.ports.clone(),
                port_conflicts: Vec::new(),
                started_at: None,
                last_error: None,
            },
        );

        // 2. Resolve `${secret:...}` references in env via Vault (zeroized after spawn).
        let mut resolved_env: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in &spec.env {
            let resolved = self.security.vault.resolve_template(v)?;
            resolved_env.insert(k.clone(), resolved.as_str().to_string());
        }

        let mut managed = spawn_managed_process(
            &spec.exe,
            &spec.args,
            spec.cwd.as_deref().map(Path::new),
            &resolved_env,
            false,
            true,
            true,
        )?;
        // Scrub env map values in memory after spawn.
        for v in resolved_env.values_mut() {
            zeroize::Zeroize::zeroize(v);
        }

        let lease = managed.to_lease("service", &spec.id);
        self.storage.insert_process_lease(&lease)?;

        let pid = managed.pid;
        let pgid_or_job = managed.pgid_or_job;
        let started_at = now_ms();
        let log_matched = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let log_regex = match &spec.health_probe {
            Some(HealthProbe::LogRegex { pattern }) => Regex::new(pattern).ok(),
            _ => None,
        };

        let mut log_tasks = Vec::new();
        if let Some(stdout) = managed.child.stdout.take() {
            log_tasks.push(spawn_log_pump(
                stdout,
                spec.scope.clone(),
                format!("service:{}", spec.id),
                LogLevel::Info,
                Arc::clone(&self.telemetry),
                log_regex.clone(),
                Arc::clone(&log_matched),
            ));
        }
        if let Some(stderr) = managed.child.stderr.take() {
            log_tasks.push(spawn_log_pump(
                stderr,
                spec.scope.clone(),
                format!("service:{}", spec.id),
                LogLevel::Warn,
                Arc::clone(&self.telemetry),
                log_regex,
                Arc::clone(&log_matched),
            ));
        }

        let running_svc = RunningService {
            spec: spec.clone(),
            pid,
            pgid_or_job,
            started_at,
            log_matched: Arc::clone(&log_matched),
            log_tasks,
            child: Arc::new(tokio::sync::Mutex::new(managed)),
        };

        self.running
            .lock()
            .await
            .insert(spec.id.clone(), running_svc);

        let health = if let Some(ref probe) = spec.health_probe {
            if wait_for_probe(probe, &log_matched, Duration::from_secs(10)).await {
                HealthState::Passing
            } else {
                HealthState::Failing
            }
        } else {
            HealthState::Passing
        };

        let status = ServiceRuntimeStatus {
            spec_id: spec.id.clone(),
            name: spec.name.clone(),
            state: ServiceState::Running,
            health,
            pid: Some(pid),
            ports: spec.ports.clone(),
            port_conflicts: Vec::new(),
            started_at: Some(started_at),
            last_error: None,
        };
        self.update_status(&spec.scope, status.clone());
        Ok(status)
    }

    async fn stop_single(
        &self,
        service_id: &str,
    ) -> Result<Option<ServiceRuntimeStatus>, RpcError> {
        let running_entry = self.running.lock().await.remove(service_id);
        let Some(entry) = running_entry else {
            return Ok(None);
        };

        self.update_status(
            &entry.spec.scope,
            ServiceRuntimeStatus {
                spec_id: entry.spec.id.clone(),
                name: entry.spec.name.clone(),
                state: ServiceState::Stopping,
                health: HealthState::Unknown,
                pid: Some(entry.pid),
                ports: entry.spec.ports.clone(),
                port_conflicts: Vec::new(),
                started_at: Some(entry.started_at),
                last_error: None,
            },
        );

        terminate_process_tree(
            entry.pid,
            entry.pgid_or_job,
            Duration::from_millis(entry.spec.stop_timeout_ms.max(200)),
        )
        .await;

        {
            let mut proc_guard = entry.child.lock().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), proc_guard.child.wait()).await;
        }
        for handle in entry.log_tasks {
            handle.abort();
        }
        let _ = self.storage.remove_process_lease(entry.pid);

        let final_status = ServiceRuntimeStatus {
            spec_id: entry.spec.id.clone(),
            name: entry.spec.name.clone(),
            state: ServiceState::Stopped,
            health: HealthState::Unknown,
            pid: None,
            ports: entry.spec.ports.clone(),
            port_conflicts: Vec::new(),
            started_at: None,
            last_error: None,
        };
        self.update_status(&entry.spec.scope, final_status.clone());
        Ok(Some(final_status))
    }

    async fn await_dependency(
        &self,
        dep_id: &str,
        condition: DependencyCondition,
        timeout: Duration,
    ) -> Result<(), RpcError> {
        let deadline = Instant::now() + timeout;
        loop {
            match condition {
                DependencyCondition::Started => {
                    if self.running.lock().await.contains_key(dep_id) {
                        return Ok(());
                    }
                }
                DependencyCondition::Ready => {
                    if self.probe_service(dep_id).await.unwrap_or(false) {
                        return Ok(());
                    }
                }
                DependencyCondition::Completed => {
                    let child_arc = {
                        self.running
                            .lock()
                            .await
                            .get(dep_id)
                            .map(|r| Arc::clone(&r.child))
                    };
                    if let Some(child_arc) = child_arc {
                        let mut guard = child_arc.lock().await;
                        if let Ok(Some(exit)) = guard.child.try_wait() {
                            if exit.success() {
                                return Ok(());
                            }
                            return Err(RpcError::conflict(format!(
                                "dependency `{dep_id}` exited with code {:?}",
                                exit.code()
                            )));
                        }
                    } else {
                        return Ok(());
                    }
                }
            }

            if Instant::now() >= deadline {
                return Err(RpcError::timeout(format!(
                    "timed out waiting for dependency `{dep_id}` ({condition:?})"
                )));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    fn update_status(
        &self,
        scope: &kova_protocol::scope::ExecutionScope,
        status: ServiceRuntimeStatus,
    ) {
        self.statuses
            .lock()
            .unwrap()
            .insert(status.spec_id.clone(), status.clone());
        self.telemetry
            .event_bus
            .emit(scope.clone(), KernelEvent::ServiceStateChanged { status });
    }
}

fn collect_service_graph(
    specs: &HashMap<String, ServiceSpec>,
) -> (Vec<String>, Vec<(String, String)>) {
    let nodes: Vec<String> = specs.keys().cloned().collect();
    let mut edges = Vec::new();
    for (id, spec) in specs {
        for dep in &spec.dependencies {
            edges.push((dep.from.clone(), id.clone()));
        }
    }
    (nodes, edges)
}

fn collect_transitive_deps(root: &str, specs: &HashMap<String, ServiceSpec>) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(curr) = stack.pop() {
        if out.insert(curr.clone()) {
            if let Some(spec) = specs.get(&curr) {
                for dep in &spec.dependencies {
                    stack.push(dep.from.clone());
                }
            }
        }
    }
    out
}

fn collect_transitive_dependents(
    root: &str,
    specs: &HashMap<String, ServiceSpec>,
    running: &HashSet<String>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(curr) = stack.pop() {
        if running.contains(&curr) && out.insert(curr.clone()) {
            for (id, spec) in specs {
                if spec.dependencies.iter().any(|d| d.from == curr) {
                    stack.push(id.clone());
                }
            }
        }
    }
    out
}

fn spawn_log_pump<R>(
    reader: R,
    scope: kova_protocol::scope::ExecutionScope,
    source: String,
    level: LogLevel,
    telemetry: Arc<TelemetryEngine>,
    log_regex: Option<Regex>,
    log_matched: Arc<std::sync::atomic::AtomicBool>,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(ref re) = log_regex {
                if re.is_match(&line) {
                    log_matched.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            telemetry
                .log_ring
                .append(scope.clone(), &source, level, &line);
            telemetry.diagnostics.ingest_text(&scope, &source, &line);
        }
    })
}

async fn wait_for_probe(
    probe: &HealthProbe,
    log_matched: &std::sync::atomic::AtomicBool,
    overall_timeout: Duration,
) -> bool {
    let deadline = Instant::now() + overall_timeout;
    while Instant::now() < deadline {
        if evaluate_probe(probe, log_matched).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

async fn evaluate_probe(probe: &HealthProbe, log_matched: &std::sync::atomic::AtomicBool) -> bool {
    match probe {
        HealthProbe::Tcp {
            host,
            port,
            timeout_ms,
        } => {
            let addr = format!("{host}:{port}");
            matches!(
                tokio::time::timeout(Duration::from_millis(*timeout_ms), TcpStream::connect(addr))
                    .await,
                Ok(Ok(_))
            )
        }
        HealthProbe::Http {
            url,
            expected_status,
            timeout_ms,
        } => probe_http_minimal(url, *expected_status, Duration::from_millis(*timeout_ms)).await,
        HealthProbe::LogRegex { .. } => log_matched.load(std::sync::atomic::Ordering::SeqCst),
        HealthProbe::ContainerHealth {
            container_id_or_name,
        } => {
            let out = Command::new("docker")
                .args([
                    "inspect",
                    "--format",
                    "{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}",
                    container_id_or_name,
                ])
                .output()
                .await;
            match out {
                Ok(res) if res.status.success() => {
                    let s = String::from_utf8_lossy(&res.stdout).trim().to_string();
                    matches!(s.as_str(), "healthy" | "running")
                }
                _ => false,
            }
        }
    }
}

async fn probe_http_minimal(url: &str, expected_status: u16, timeout: Duration) -> bool {
    let Some(stripped) = url.strip_prefix("http://") else {
        return false;
    };
    let (host_port, path) = match stripped.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (stripped, "/".to_string()),
    };
    let connect_addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };

    let fut = async {
        let mut stream = TcpStream::connect(&connect_addr).await.ok()?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.ok()?;
        let mut buf = [0u8; 256];
        let n = stream.read(&mut buf).await.ok()?;
        let line = String::from_utf8_lossy(&buf[..n]);
        let status: u16 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(status == expected_status)
    };

    matches!(tokio::time::timeout(timeout, fut).await, Ok(Some(true)))
}
