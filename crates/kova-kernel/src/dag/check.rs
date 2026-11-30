use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kova_protocol::dag::{CheckSpec, TestCaseResult, TestCaseStatus, TestReport};
use kova_protocol::mcp::strip_ansi;
use kova_protocol::rpc::RpcError;
use kova_protocol::security::RiskLevel;
use kova_protocol::telemetry::{
    DiagnosticSeverity, KernelEvent, LogLevel, RemediationAction, RemediationPlan, RemediationTier,
    RemediationVerifyAction,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::platform::process::{spawn_managed_process, terminate_process_tree};
use crate::security::SecurityEngine;
use crate::telemetry::TelemetryEngine;

/// Executes `CheckSpec` suites and emits normalized `TestReport` + failure diagnostics.
pub struct CheckRunner {
    specs: Mutex<HashMap<String, CheckSpec>>,
    reports: Mutex<HashMap<String, TestReport>>,
    security: Arc<SecurityEngine>,
    telemetry: Arc<TelemetryEngine>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StructuredCheckPayload {
    cases: Vec<TestCaseResult>,
    #[serde(default)]
    artifacts: Vec<String>,
}

impl CheckRunner {
    pub fn new(security: Arc<SecurityEngine>, telemetry: Arc<TelemetryEngine>) -> Self {
        Self {
            specs: Mutex::new(HashMap::new()),
            reports: Mutex::new(HashMap::new()),
            security,
            telemetry,
        }
    }

    pub fn register(&self, spec: CheckSpec) {
        self.specs.lock().unwrap().insert(spec.id.clone(), spec);
    }

    pub fn list_specs(&self) -> Vec<CheckSpec> {
        let mut out: Vec<CheckSpec> = self.specs.lock().unwrap().values().cloned().collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn latest_report(&self, check_id: &str) -> Option<TestReport> {
        self.reports.lock().unwrap().get(check_id).cloned()
    }

    pub fn list_reports(&self) -> Vec<TestReport> {
        let mut out: Vec<TestReport> = self.reports.lock().unwrap().values().cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out
    }

    /// Runs a registered `CheckSpec` (or all checks if `check_id` is `None`).
    pub async fn run(&self, check_id: &str, failed_only: bool) -> Result<TestReport, RpcError> {
        let spec = self
            .specs
            .lock()
            .unwrap()
            .get(check_id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("check `{check_id}` not registered")))?;
        self.run_spec(&spec, failed_only).await
    }

    pub async fn run_spec(
        &self,
        spec: &CheckSpec,
        failed_only: bool,
    ) -> Result<TestReport, RpcError> {
        let started = Instant::now();
        let run_id = format!("chk-{}", Uuid::new_v4().simple());

        let args = if failed_only && !spec.failed_only_args.is_empty() {
            spec.failed_only_args.clone()
        } else {
            spec.args.clone()
        };

        let mut managed = spawn_managed_process(
            &spec.exe,
            &args,
            spec.cwd.as_deref().map(Path::new),
            &spec.env,
            false,
            true,
            true,
        )?;

        let pid = managed.pid;
        let pgid = managed.pgid_or_job;
        let stdout = managed.child.stdout.take();
        let stderr = managed.child.stderr.take();

        let out_handle = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut s) = stdout {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let err_handle = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut s) = stderr {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            }
            String::from_utf8_lossy(&buf).into_owned()
        });

        let timeout = Duration::from_millis(spec.timeout_ms.unwrap_or(5 * 60 * 1000));
        let exit = match tokio::time::timeout(timeout, managed.child.wait()).await {
            Ok(Ok(status)) => status.success(),
            Ok(Err(e)) => {
                return Err(RpcError::internal(format!("check wait error: {e}")));
            }
            Err(_) => {
                terminate_process_tree(pid, pgid, Duration::from_secs(2)).await;
                let _ = managed.child.wait().await;
                false
            }
        };

        let raw_stdout = out_handle.await.unwrap_or_default();
        let raw_stderr = err_handle.await.unwrap_or_default();
        let clean_stdout = self.security.redactor.redact(&strip_ansi(&raw_stdout));
        let clean_stderr = self.security.redactor.redact(&strip_ansi(&raw_stderr));

        let source = format!("check:{}", spec.id);
        for line in clean_stdout.lines() {
            self.telemetry
                .log_ring
                .append(spec.scope.clone(), &source, LogLevel::Info, line);
        }
        for line in clean_stderr.lines() {
            self.telemetry
                .log_ring
                .append(spec.scope.clone(), &source, LogLevel::Warn, line);
        }

        let duration_ms = started.elapsed().as_millis() as u64;

        // Parse structured Kova JSON test payload if present, otherwise emit a single normalized case.
        let (cases, artifacts) = if let Some(payload) = parse_structured_test_json(&clean_stdout) {
            (payload.cases, payload.artifacts)
        } else {
            let status = if exit {
                TestCaseStatus::Passed
            } else {
                TestCaseStatus::Failed
            };
            let msg = if exit {
                None
            } else {
                let snippet = if !clean_stderr.trim().is_empty() {
                    clean_stderr.trim().to_string()
                } else {
                    clean_stdout.trim().to_string()
                };
                Some(snippet)
            };
            (
                vec![TestCaseResult {
                    id: format!("{}:main", spec.id),
                    name: spec.name.clone(),
                    suite: Some(spec.id.clone()),
                    status,
                    duration_ms,
                    file_path: None,
                    line: None,
                    col: None,
                    message: msg,
                    stack_trace: None,
                }],
                Vec::new(),
            )
        };

        let passed = cases
            .iter()
            .filter(|c| c.status == TestCaseStatus::Passed)
            .count() as u32;
        let failed = cases
            .iter()
            .filter(|c| c.status == TestCaseStatus::Failed)
            .count() as u32;
        let skipped = cases
            .iter()
            .filter(|c| c.status == TestCaseStatus::Skipped)
            .count() as u32;

        // Push every failed test case directly into the P4 Diagnostic Bus with R3 IDE jump plan.
        for case in cases.iter().filter(|c| c.status == TestCaseStatus::Failed) {
            let mut remediations = Vec::new();
            if let Some(ref fp) = case.file_path {
                remediations.push(RemediationPlan {
                    id: format!("rem-ide-{}", Uuid::new_v4().simple()),
                    tier: RemediationTier::R3,
                    risk: RiskLevel::Read,
                    title: format!("Open `{}` in external IDE", fp),
                    description: format!("Jump directly to failing check `{}`", case.name),
                    preview_command: None,
                    affected_resources: vec![fp.clone()],
                    action: RemediationAction::OpenInIde {
                        file_path: fp.clone(),
                        line: case.line,
                        col: case.col,
                    },
                    verify_action: RemediationVerifyAction::RerunCheck {
                        check_id: spec.id.clone(),
                        failed_only: true,
                    },
                });
            }

            self.telemetry.diagnostics.ingest_structured(
                spec.scope.clone(),
                DiagnosticSeverity::Error,
                &source,
                &format!("Check `{}` failed: {}", spec.id, case.name),
                case.message
                    .as_deref()
                    .or(case.stack_trace.as_deref())
                    .unwrap_or("assertion failed"),
                case.file_path.clone(),
                case.line,
                case.col,
                remediations,
            );
        }

        let report = TestReport {
            run_id,
            check_id: spec.id.clone(),
            scope: spec.scope.clone(),
            passed,
            failed,
            skipped,
            duration_ms,
            cases,
            artifacts,
            created_at: now_ms(),
        };

        self.reports
            .lock()
            .unwrap()
            .insert(spec.id.clone(), report.clone());
        self.telemetry.event_bus.emit(
            spec.scope.clone(),
            KernelEvent::CheckCompleted {
                report: report.clone(),
            },
        );
        Ok(report)
    }
}

fn parse_structured_test_json(stdout: &str) -> Option<StructuredCheckPayload> {
    let trimmed = stdout.trim();
    if let Ok(payload) = serde_json::from_str::<StructuredCheckPayload>(trimmed) {
        return Some(payload);
    }
    // Also support single-line JSON emitted on the last non-empty line.
    for line in trimmed.lines().rev() {
        let l = line.trim();
        if l.starts_with('{') && l.ends_with('}') {
            if let Ok(payload) = serde_json::from_str::<StructuredCheckPayload>(l) {
                return Some(payload);
            }
        }
    }
    None
}
