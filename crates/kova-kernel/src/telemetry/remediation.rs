use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::telemetry::{
    KernelEvent, RemediationAction, RemediationPlan, RemediationVerifyAction,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

use crate::platform::open_in_external_ide;
use crate::platform::port::{check_port_owner, is_port_free};
use crate::platform::process::terminate_process_tree;
use crate::security::gate::{GateContext, GateDecision};
use crate::security::SecurityEngine;
use crate::telemetry::diagnostics::DiagnosticBus;
use crate::telemetry::event_bus::EventBus;

/// Hooks supplied by `KovaKernel` so P4 remediation can trigger service/check/module actions
/// without creating circular crate-internal module dependencies.
pub trait RemediationCallbacks: Send + Sync {
    fn start_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), RpcError>> + Send + 'a>>;

    fn restart_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), RpcError>> + Send + 'a>>;

    fn probe_service<'a>(
        &'a self,
        service_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, RpcError>> + Send + 'a>>;

    fn rerun_check<'a>(
        &'a self,
        check_id: &'a str,
        failed_only: bool,
    ) -> Pin<Box<dyn Future<Output = Result<bool, RpcError>> + Send + 'a>>;

    fn invoke_module_action<'a>(
        &'a self,
        caller: ClientKind,
        module_id: &'a str,
        action: &'a str,
        scope: ExecutionScope,
        input: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>>;
}

/// Execution result of applying an R1 / R2 / R3 remediation plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationOutcome {
    pub remediation_id: String,
    pub diagnostic_id: Option<String>,
    pub applied: bool,
    pub verified: bool,
    pub resolved: bool,
    pub output: String,
}

/// P4 R1/R2/R3 Remediation executor with SafetyGate enforcement, audit logging, and auto-verification.
pub struct RemediationEngine {
    security: Arc<SecurityEngine>,
    diagnostics: Arc<DiagnosticBus>,
    event_bus: Arc<EventBus>,
}

impl RemediationEngine {
    pub fn new(
        security: Arc<SecurityEngine>,
        diagnostics: Arc<DiagnosticBus>,
        event_bus: Arc<EventBus>,
    ) -> Self {
        Self {
            security,
            diagnostics,
            event_bus,
        }
    }

    /// Executes a remediation plan by ID (looked up in the diagnostic bus) or explicit `plan`.
    #[allow(clippy::too_many_arguments)]
    pub async fn apply(
        &self,
        caller: ClientKind,
        scope: ExecutionScope,
        env_tier: EnvTier,
        diagnostic_id: Option<String>,
        plan: &RemediationPlan,
        approval_id: Option<&str>,
        callbacks: Option<&dyn RemediationCallbacks>,
    ) -> Result<RemediationOutcome, RpcError> {
        let start = Instant::now();
        let target = plan
            .affected_resources
            .first()
            .cloned()
            .unwrap_or_else(|| plan.id.clone());

        let expected_digest = crate::security::gate::SafetyGate::compute_intent_digest(
            "remediation.apply",
            &target,
            env_tier,
            plan.risk,
            plan.preview_command.as_deref(),
        );
        let has_valid_approval = self
            .security
            .gate
            .verify_approval(approval_id, &expected_digest)?;

        let decision = self.security.gate.evaluate(&GateContext {
            caller,
            env_tier,
            risk: plan.risk,
            session_unlocked: true,
            in_explicit_tx: true,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
            has_valid_approval,
        });

        match decision {
            GateDecision::Allow => {}
            GateDecision::RequireApproval { reason } => {
                let req = self.security.gate.create_approval(
                    caller,
                    scope.clone(),
                    "remediation.apply",
                    &target,
                    env_tier,
                    plan.risk,
                    &plan.title,
                    plan.preview_command.as_deref(),
                )?;
                self.event_bus.emit(
                    scope.clone(),
                    KernelEvent::ApprovalCreated {
                        request: req.clone(),
                    },
                );
                let _ = self.security.audit.record(
                    caller.as_str(),
                    caller,
                    scope,
                    "remediation.apply",
                    &target,
                    env_tier,
                    plan.risk,
                    "awaiting_approval",
                    start.elapsed().as_millis() as u64,
                    None,
                    Some(&reason),
                );
                return Err(RpcError::approval_required(reason, req.approval_id));
            }
            GateDecision::ReadOnlyLocked { reason } => {
                return Err(RpcError::read_only_locked(reason));
            }
            GateDecision::Deny { reason } => {
                return Err(RpcError::unauthorized(reason));
            }
        }

        let exec_output = match &plan.action {
            RemediationAction::ExecCommand { exe, args, cwd } => {
                let mut cmd = Command::new(exe);
                cmd.args(args);
                if let Some(dir) = cwd {
                    cmd.current_dir(Path::new(dir));
                }
                let out = cmd.output().await.map_err(|e| {
                    RpcError::internal(format!("remediation command `{exe}` failed: {e}"))
                })?;
                let combined = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let clean = self.security.redactor.redact(&combined);
                if !out.status.success() {
                    let _ = self.security.audit.record(
                        caller.as_str(),
                        caller,
                        scope,
                        "remediation.apply",
                        &target,
                        env_tier,
                        plan.risk,
                        "failed",
                        start.elapsed().as_millis() as u64,
                        None,
                        Some(&clean),
                    );
                    return Err(RpcError::internal(format!(
                        "remediation exited with {}: {}",
                        out.status.code().unwrap_or(-1),
                        clean
                    )));
                }
                clean
            }
            RemediationAction::KillPortOwner { port } => {
                if let Some(owner) = check_port_owner(*port) {
                    if let Some(pid) = owner.pid {
                        terminate_process_tree(pid, pid as i64, Duration::from_secs(2)).await;
                        format!("terminated port {port} owner pid={pid}")
                    } else {
                        return Err(RpcError::conflict(format!(
                            "port {port} is occupied but owner PID could not be identified"
                        )));
                    }
                } else {
                    format!("port {port} is already free")
                }
            }
            RemediationAction::StartService { service_id } => {
                let cb = callbacks.ok_or_else(|| {
                    RpcError::internal("service remediation callbacks unavailable")
                })?;
                cb.start_service(service_id).await?;
                format!("started service `{service_id}`")
            }
            RemediationAction::RestartService { service_id } => {
                let cb = callbacks.ok_or_else(|| {
                    RpcError::internal("service remediation callbacks unavailable")
                })?;
                cb.restart_service(service_id).await?;
                format!("restarted service `{service_id}`")
            }
            RemediationAction::OpenInIde {
                file_path,
                line,
                col,
            } => open_in_external_ide(file_path, *line, *col, None)?,
            RemediationAction::ModuleInvoke {
                module_id,
                action,
                input,
            } => {
                let cb = callbacks.ok_or_else(|| {
                    RpcError::internal("module remediation callbacks unavailable")
                })?;
                let val = cb
                    .invoke_module_action(caller, module_id, action, scope.clone(), input.clone())
                    .await?;
                self.security.redactor.redact(&val.to_string())
            }
            RemediationAction::ManualGuide { instructions } => instructions.clone(),
        };

        // Run automatic post-fix verification.
        let verified = self
            .run_verification(&plan.verify_action, callbacks)
            .await
            .unwrap_or(false);

        let mut resolved = false;
        if verified {
            if let Some(ref diag_id) = diagnostic_id {
                resolved = self.diagnostics.resolve(diag_id);
            }
        }

        let _ = self.security.audit.record(
            caller.as_str(),
            caller,
            scope,
            "remediation.apply",
            &target,
            env_tier,
            plan.risk,
            if verified { "verified" } else { "applied" },
            start.elapsed().as_millis() as u64,
            None,
            Some(&exec_output),
        );

        Ok(RemediationOutcome {
            remediation_id: plan.id.clone(),
            diagnostic_id,
            applied: true,
            verified,
            resolved,
            output: exec_output,
        })
    }

    async fn run_verification(
        &self,
        verify: &RemediationVerifyAction,
        callbacks: Option<&dyn RemediationCallbacks>,
    ) -> Result<bool, RpcError> {
        match verify {
            RemediationVerifyAction::None => Ok(true),
            RemediationVerifyAction::CheckPortFree { port } => {
                for _ in 0..10 {
                    if is_port_free(*port) {
                        return Ok(true);
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Ok(false)
            }
            RemediationVerifyAction::ProbeService { service_id } => {
                let Some(cb) = callbacks else {
                    return Ok(false);
                };
                cb.probe_service(service_id).await
            }
            RemediationVerifyAction::RerunCheck {
                check_id,
                failed_only,
            } => {
                let Some(cb) = callbacks else {
                    return Ok(false);
                };
                cb.rerun_check(check_id, *failed_only).await
            }
            RemediationVerifyAction::RunCommand { exe, args, cwd } => {
                let mut cmd = Command::new(exe);
                cmd.args(args);
                if let Some(dir) = cwd {
                    cmd.current_dir(Path::new(dir));
                }
                let out = cmd.output().await.map_err(|e| {
                    RpcError::internal(format!("verify command `{exe}` failed: {e}"))
                })?;
                Ok(out.status.success())
            }
        }
    }
}
