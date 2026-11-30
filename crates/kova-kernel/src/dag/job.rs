use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kova_protocol::dag::{JobSpec, JobStepSpec, PipelineRun, StepRunRecord, StepRunStatus};
use kova_protocol::rpc::RpcError;
use kova_protocol::telemetry::{KernelEvent, LogLevel};
use tokio::sync::watch;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::dag::graph::topological_layers;
use crate::hub::artifact::ArtifactRegistry;
use crate::platform::now_ms;
use crate::platform::process::{spawn_managed_process, terminate_process_tree};
use crate::security::SecurityEngine;
use crate::storage::KernelStorage;
use crate::telemetry::TelemetryEngine;

/// Executes multi-step `JobSpec` / `PipelineSpec` DAGs with concurrent layers, cancellation,
/// artifact lineage registration, and single-step retry.
pub struct JobRunner {
    specs: Mutex<HashMap<String, JobSpec>>,
    runs: Mutex<HashMap<String, PipelineRun>>,
    cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    storage: Arc<KernelStorage>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
    artifacts: Arc<ArtifactRegistry>,
}

impl JobRunner {
    pub fn new(
        storage: Arc<KernelStorage>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
        artifacts: Arc<ArtifactRegistry>,
    ) -> Self {
        Self {
            specs: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            storage,
            security,
            telemetry,
            artifacts,
        }
    }

    pub async fn run(&self, spec: JobSpec) -> Result<PipelineRun, RpcError> {
        let nodes: Vec<String> = spec.steps.iter().map(|s| s.id.clone()).collect();
        let mut edges = Vec::new();
        for step in &spec.steps {
            for dep in &step.depends_on {
                edges.push((dep.clone(), step.id.clone()));
            }
        }
        let layers = topological_layers(&nodes, &edges).map_err(|cycle| {
            RpcError::conflict(format!(
                "job/pipeline dependency cycle detected: {}",
                cycle.join(" -> ")
            ))
        })?;

        let run_id = format!("run-{}", Uuid::new_v4().simple());
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancels
            .lock()
            .unwrap()
            .insert(run_id.clone(), cancel_tx);
        self.specs
            .lock()
            .unwrap()
            .insert(run_id.clone(), spec.clone());

        let step_map: HashMap<String, JobStepSpec> = spec
            .steps
            .iter()
            .cloned()
            .map(|s| (s.id.clone(), s))
            .collect();

        let mut run = PipelineRun {
            run_id: run_id.clone(),
            spec_id: spec.id.clone(),
            scope: spec.scope.clone(),
            status: StepRunStatus::Running,
            steps: spec
                .steps
                .iter()
                .map(|s| StepRunRecord {
                    step_id: s.id.clone(),
                    status: StepRunStatus::Pending,
                    exit_code: None,
                    started_at: None,
                    finished_at: None,
                    produced_artifacts: Vec::new(),
                    error: None,
                })
                .collect(),
            input_artifacts: spec.input_artifacts.clone(),
            output_artifacts: Vec::new(),
            started_at: now_ms(),
            finished_at: None,
        };
        self.save_and_emit(&run);

        let mut overall_failed = false;
        let mut overall_cancelled = false;

        for layer in layers {
            if *cancel_rx.borrow() {
                overall_cancelled = true;
                break;
            }
            if overall_failed {
                break;
            }

            let mut set = JoinSet::new();
            for step_id in layer {
                let Some(step_spec) = step_map.get(&step_id).cloned() else {
                    continue;
                };
                self.mark_step_running(&run_id, &step_id);

                let scope = spec.scope.clone();
                let rid = run_id.clone();
                let storage = Arc::clone(&self.storage);
                let security = Arc::clone(&self.security);
                let telemetry = Arc::clone(&self.telemetry);
                let artifacts = Arc::clone(&self.artifacts);
                let mut rx = cancel_rx.clone();

                set.spawn(async move {
                    execute_single_step(
                        &rid, &scope, &step_spec, &storage, &security, &telemetry, &artifacts,
                        &mut rx,
                    )
                    .await
                });
            }

            while let Some(res) = set.join_next().await {
                let record = match res {
                    Ok(rec) => rec,
                    Err(err) => StepRunRecord {
                        step_id: "unknown".to_string(),
                        status: StepRunStatus::Failed,
                        exit_code: None,
                        started_at: Some(now_ms()),
                        finished_at: Some(now_ms()),
                        produced_artifacts: Vec::new(),
                        error: Some(format!("step worker panicked: {err}")),
                    },
                };

                if record.status == StepRunStatus::Failed {
                    overall_failed = true;
                } else if record.status == StepRunStatus::Cancelled {
                    overall_cancelled = true;
                }

                for art_id in &record.produced_artifacts {
                    if !run.output_artifacts.contains(art_id) {
                        run.output_artifacts.push(art_id.clone());
                    }
                }
                if let Some(slot) = run.steps.iter_mut().find(|s| s.step_id == record.step_id) {
                    *slot = record;
                }
                self.save_and_emit(&run);
            }
        }

        // Mark remaining untouched steps skipped/cancelled.
        for step in &mut run.steps {
            if step.status == StepRunStatus::Pending {
                step.status = if overall_cancelled {
                    StepRunStatus::Cancelled
                } else {
                    StepRunStatus::Skipped
                };
            }
        }
        run.status = if overall_cancelled {
            StepRunStatus::Cancelled
        } else if overall_failed {
            StepRunStatus::Failed
        } else {
            StepRunStatus::Succeeded
        };
        run.finished_at = Some(now_ms());
        self.save_and_emit(&run);
        self.cancels.lock().unwrap().remove(&run_id);

        Ok(run)
    }

    pub fn status(&self, run_id: &str) -> Option<PipelineRun> {
        self.runs.lock().unwrap().get(run_id).cloned()
    }

    pub fn cancel(&self, run_id: &str) -> bool {
        if let Some(tx) = self.cancels.lock().unwrap().get(run_id) {
            let _ = tx.send(true);
            return true;
        }
        false
    }

    /// Retries a single failed step inside a previous `PipelineRun`.
    pub async fn retry_step(&self, run_id: &str, step_id: &str) -> Result<PipelineRun, RpcError> {
        let spec = self
            .specs
            .lock()
            .unwrap()
            .get(run_id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("pipeline run `{run_id}` not found")))?;
        let step_spec = spec
            .steps
            .iter()
            .find(|s| s.id == step_id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("step `{step_id}` not found")))?;

        let (_tx, mut rx) = watch::channel(false);
        let rec = execute_single_step(
            run_id,
            &spec.scope,
            &step_spec,
            &self.storage,
            &self.security,
            &self.telemetry,
            &self.artifacts,
            &mut rx,
        )
        .await;

        let mut runs = self.runs.lock().unwrap();
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| RpcError::not_found(format!("pipeline run `{run_id}` not found")))?;

        for art_id in &rec.produced_artifacts {
            if !run.output_artifacts.contains(art_id) {
                run.output_artifacts.push(art_id.clone());
            }
        }
        if let Some(slot) = run.steps.iter_mut().find(|s| s.step_id == step_id) {
            *slot = rec;
        }
        let all_ok = run
            .steps
            .iter()
            .all(|s| s.status == StepRunStatus::Succeeded);
        run.status = if all_ok {
            StepRunStatus::Succeeded
        } else {
            StepRunStatus::Failed
        };
        let cloned = run.clone();
        drop(runs);
        self.save_and_emit(&cloned);
        Ok(cloned)
    }

    fn mark_step_running(&self, run_id: &str, step_id: &str) {
        let mut runs = self.runs.lock().unwrap();
        if let Some(run) = runs.get_mut(run_id) {
            if let Some(slot) = run.steps.iter_mut().find(|s| s.step_id == step_id) {
                slot.status = StepRunStatus::Running;
                slot.started_at = Some(now_ms());
            }
            let cloned = run.clone();
            drop(runs);
            self.telemetry.event_bus.emit(
                cloned.scope.clone(),
                KernelEvent::PipelineUpdated { run: cloned },
            );
        }
    }

    fn save_and_emit(&self, run: &PipelineRun) {
        self.runs
            .lock()
            .unwrap()
            .insert(run.run_id.clone(), run.clone());
        self.telemetry.event_bus.emit(
            run.scope.clone(),
            KernelEvent::PipelineUpdated { run: run.clone() },
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_step(
    run_id: &str,
    scope: &kova_protocol::scope::ExecutionScope,
    step: &JobStepSpec,
    storage: &KernelStorage,
    security: &SecurityEngine,
    telemetry: &TelemetryEngine,
    artifacts: &ArtifactRegistry,
    cancel_rx: &mut watch::Receiver<bool>,
) -> StepRunRecord {
    let started_at = now_ms();

    let mut env = BTreeMap::new();
    for (k, v) in &step.env {
        match security.vault.resolve_template(v) {
            Ok(resolved) => {
                env.insert(k.clone(), resolved.as_str().to_string());
            }
            Err(err) => {
                return StepRunRecord {
                    step_id: step.id.clone(),
                    status: StepRunStatus::Failed,
                    exit_code: None,
                    started_at: Some(started_at),
                    finished_at: Some(now_ms()),
                    produced_artifacts: Vec::new(),
                    error: Some(err.message),
                };
            }
        }
    }

    let mut managed = match spawn_managed_process(
        &step.exe,
        &step.args,
        step.cwd.as_deref().map(Path::new),
        &env,
        false,
        true,
        true,
    ) {
        Ok(m) => m,
        Err(err) => {
            return StepRunRecord {
                step_id: step.id.clone(),
                status: StepRunStatus::Failed,
                exit_code: None,
                started_at: Some(started_at),
                finished_at: Some(now_ms()),
                produced_artifacts: Vec::new(),
                error: Some(err.message),
            };
        }
    };

    for v in env.values_mut() {
        zeroize::Zeroize::zeroize(v);
    }

    let pid = managed.pid;
    let pgid = managed.pgid_or_job;
    let _ = storage.insert_process_lease(&managed.to_lease("job-step", run_id));

    let source = format!("job:{run_id}:{}", step.id);
    let stdout = managed.child.stdout.take();
    let stderr = managed.child.stderr.take();

    let out_task = tokio::spawn(async move {
        let mut captured = String::new();
        if let Some(mut s) = stdout {
            let mut buf = Vec::new();
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            captured.push_str(&String::from_utf8_lossy(&buf));
        }
        captured
    });
    let err_task = tokio::spawn(async move {
        let mut captured = String::new();
        if let Some(mut s) = stderr {
            let mut buf = Vec::new();
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            captured.push_str(&String::from_utf8_lossy(&buf));
        }
        captured
    });

    let timeout_dur = Duration::from_millis(step.timeout_ms.unwrap_or(10 * 60 * 1000));
    let wait_res = tokio::select! {
        _ = cancel_rx.changed() => {
            terminate_process_tree(pid, pgid, Duration::from_secs(2)).await;
            let _ = managed.child.wait().await;
            let _ = storage.remove_process_lease(pid);
            return StepRunRecord {
                step_id: step.id.clone(),
                status: StepRunStatus::Cancelled,
                exit_code: None,
                started_at: Some(started_at),
                finished_at: Some(now_ms()),
                produced_artifacts: Vec::new(),
                error: Some("cancelled by caller".to_string()),
            };
        }
        res = tokio::time::timeout(timeout_dur, managed.child.wait()) => res,
    };

    let _ = storage.remove_process_lease(pid);

    let (status, exit_code, mut error) = match wait_res {
        Ok(Ok(exit)) => {
            let code = exit.code();
            if exit.success() {
                (StepRunStatus::Succeeded, code, None)
            } else {
                (
                    StepRunStatus::Failed,
                    code,
                    Some(format!("step exited with code {:?}", code)),
                )
            }
        }
        Ok(Err(e)) => (
            StepRunStatus::Failed,
            None,
            Some(format!("failed waiting on step: {e}")),
        ),
        Err(_) => {
            terminate_process_tree(pid, pgid, Duration::from_secs(2)).await;
            let _ = managed.child.wait().await;
            (
                StepRunStatus::Failed,
                None,
                Some(format!(
                    "step timed out after {}ms",
                    timeout_dur.as_millis()
                )),
            )
        }
    };

    let stdout_text = out_task.await.unwrap_or_default();
    let stderr_text = err_task.await.unwrap_or_default();

    for line in stdout_text.lines() {
        telemetry
            .log_ring
            .append(scope.clone(), &source, LogLevel::Info, line);
    }
    for line in stderr_text.lines() {
        telemetry
            .log_ring
            .append(scope.clone(), &source, LogLevel::Warn, line);
    }

    let combined = format!("{stdout_text}\n{stderr_text}");
    telemetry.diagnostics.ingest_text(scope, &source, &combined);

    let mut produced_artifacts = Vec::new();
    if status == StepRunStatus::Succeeded {
        for art in &step.output_artifacts {
            let art_path = if Path::new(&art.path).is_absolute() {
                std::path::PathBuf::from(&art.path)
            } else if let Some(ref cwd) = step.cwd {
                Path::new(cwd).join(&art.path)
            } else {
                std::path::PathBuf::from(&art.path)
            };

            let mut meta = BTreeMap::new();
            meta.insert("stepId".to_string(), serde_json::json!(step.id));
            meta.insert("runId".to_string(), serde_json::json!(run_id));

            match artifacts.register(scope.clone(), &art.kind, &art.mime, &art_path, run_id, meta) {
                Ok(rec) => produced_artifacts.push(rec.id),
                Err(e) => {
                    error = Some(format!(
                        "step succeeded but failed registering artifact `{}`: {}",
                        art.path, e.message
                    ));
                }
            }
        }
    }

    StepRunRecord {
        step_id: step.id.clone(),
        status,
        exit_code,
        started_at: Some(started_at),
        finished_at: Some(now_ms()),
        produced_artifacts,
        error,
    }
}
