use std::sync::Arc;

use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::security::{ApprovalDecision, ApprovalRequest, RiskLevel};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::platform::now_ms;
use crate::security::vault::Redactor;
use crate::storage::KernelStorage;

/// Default approval validity window (5 minutes).
pub const DEFAULT_APPROVAL_TTL_MS: u64 = 5 * 60 * 1000;

/// Context supplied to `SafetyGate::evaluate`.
#[derive(Debug, Clone)]
pub struct GateContext {
    pub caller: ClientKind,
    pub env_tier: EnvTier,
    pub risk: RiskLevel,
    /// True if a time-limited write unlock is active on the target session.
    pub session_unlocked: bool,
    /// True if an explicit DB transaction is active (required for Prod Mutate).
    pub in_explicit_tx: bool,
    /// True if a Prod connection explicitly permits destructive statements.
    pub allow_prod_destructive: bool,
    /// True if a Prod connection explicitly authorizes read-only MCP queries.
    pub mcp_authorized_prod_read: bool,
    /// True if the caller supplied a valid, matching, approved `approval_id`.
    pub has_valid_approval: bool,
}

/// Outcome of evaluating the 4-tier EnvTier × 3-tier RiskLevel × 3-tier ClientKind matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    Allow,
    RequireApproval { reason: String },
    ReadOnlyLocked { reason: String },
    Deny { reason: String },
}

/// Kernel P5 Safety Gate enforcing trust boundaries and environment locks.
pub struct SafetyGate {
    storage: Arc<KernelStorage>,
    redactor: Redactor,
}

impl SafetyGate {
    pub fn new(storage: Arc<KernelStorage>, redactor: Redactor) -> Self {
        Self { storage, redactor }
    }

    /// Computes a deterministic SHA-256 intent digest binding an approval to exact target semantics.
    pub fn compute_intent_digest(
        action: &str,
        target: &str,
        env_tier: EnvTier,
        risk: RiskLevel,
        preview_command: Option<&str>,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(action.as_bytes());
        hasher.update(b"|");
        hasher.update(target.as_bytes());
        hasher.update(b"|");
        hasher.update(env_tier.as_str().as_bytes());
        hasher.update(b"|");
        hasher.update(risk.as_str().as_bytes());
        hasher.update(b"|");
        if let Some(cmd) = preview_command {
            hasher.update(cmd.as_bytes());
        }
        hex::encode(hasher.finalize())
    }

    /// Evaluates the exact four-tier environment × three-tier risk security matrix.
    pub fn evaluate(&self, ctx: &GateContext) -> GateDecision {
        match ctx.caller {
            ClientKind::McpAgent => self.evaluate_mcp(ctx),
            ClientKind::DesktopTrusted | ClientKind::CliInteractive => {
                self.evaluate_local_user(ctx)
            }
        }
    }

    fn evaluate_mcp(&self, ctx: &GateContext) -> GateDecision {
        match ctx.env_tier {
            EnvTier::Local | EnvTier::Dev => match ctx.risk {
                RiskLevel::Read => GateDecision::Allow,
                RiskLevel::Mutate | RiskLevel::Destructive => {
                    if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: format!(
                                "mcp-agent cannot execute {:?} operation on {:?} without local user approval",
                                ctx.risk, ctx.env_tier
                            ),
                        }
                    }
                }
            },
            EnvTier::Staging => match ctx.risk {
                RiskLevel::Read => GateDecision::Allow,
                RiskLevel::Mutate | RiskLevel::Destructive => GateDecision::Deny {
                    reason: "mcp-agent is strictly read-only on staging environments".to_string(),
                },
            },
            EnvTier::Prod => match ctx.risk {
                RiskLevel::Read => {
                    if ctx.mcp_authorized_prod_read {
                        GateDecision::Allow
                    } else {
                        GateDecision::Deny {
                            reason: "prod read access via mcp-agent requires explicit connection authorization"
                                .to_string(),
                        }
                    }
                }
                RiskLevel::Mutate | RiskLevel::Destructive => GateDecision::Deny {
                    reason: "mcp-agent is strictly prohibited from mutating or destructive actions on prod"
                        .to_string(),
                },
            },
        }
    }

    fn evaluate_local_user(&self, ctx: &GateContext) -> GateDecision {
        match ctx.env_tier {
            EnvTier::Local | EnvTier::Dev => match ctx.risk {
                RiskLevel::Read | RiskLevel::Mutate => GateDecision::Allow,
                RiskLevel::Destructive => {
                    if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: format!(
                                "destructive operation on {:?} requires explicit confirmation",
                                ctx.env_tier
                            ),
                        }
                    }
                }
            },
            EnvTier::Staging => match ctx.risk {
                RiskLevel::Read => GateDecision::Allow,
                RiskLevel::Mutate => {
                    if !ctx.session_unlocked {
                        GateDecision::ReadOnlyLocked {
                            reason: "staging environment is read-only locked; unlock session first"
                                .to_string(),
                        }
                    } else if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: "staging write operation requires explicit approval"
                                .to_string(),
                        }
                    }
                }
                RiskLevel::Destructive => {
                    if !ctx.session_unlocked {
                        GateDecision::ReadOnlyLocked {
                            reason: "staging environment is read-only locked; unlock session first"
                                .to_string(),
                        }
                    } else if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: "staging destructive operation requires strong confirmation"
                                .to_string(),
                        }
                    }
                }
            },
            EnvTier::Prod => match ctx.risk {
                RiskLevel::Read => GateDecision::Allow,
                RiskLevel::Mutate => {
                    if !ctx.session_unlocked {
                        GateDecision::ReadOnlyLocked {
                            reason: "prod environment is read-only locked; acquire time-limited unlock first"
                                .to_string(),
                        }
                    } else if !ctx.in_explicit_tx {
                        GateDecision::ReadOnlyLocked {
                            reason: "prod mutation requires an active explicit transaction (BEGIN)"
                                .to_string(),
                        }
                    } else if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: "prod write operation requires strong confirmation".to_string(),
                        }
                    }
                }
                RiskLevel::Destructive => {
                    if !ctx.allow_prod_destructive {
                        GateDecision::Deny {
                            reason:
                                "destructive operations are disabled on prod connections by default"
                                    .to_string(),
                        }
                    } else if !ctx.session_unlocked {
                        GateDecision::ReadOnlyLocked {
                            reason: "prod environment is read-only locked".to_string(),
                        }
                    } else if ctx.has_valid_approval {
                        GateDecision::Allow
                    } else {
                        GateDecision::RequireApproval {
                            reason: "prod destructive operation requires explicit strong approval"
                                .to_string(),
                        }
                    }
                }
            },
        }
    }

    /// Creates and persists a pending approval bound to caller, target, and intent digest.
    #[allow(clippy::too_many_arguments)]
    pub fn create_approval(
        &self,
        caller: ClientKind,
        scope: ExecutionScope,
        action: &str,
        target: &str,
        env_tier: EnvTier,
        risk: RiskLevel,
        summary: &str,
        preview_command: Option<&str>,
    ) -> Result<ApprovalRequest, RpcError> {
        let clean_target = self.redactor.redact(target);
        let clean_summary = self.redactor.redact(summary);
        let clean_preview = preview_command.map(|p| self.redactor.redact(p));
        let intent_digest = Self::compute_intent_digest(
            action,
            &clean_target,
            env_tier,
            risk,
            clean_preview.as_deref(),
        );
        let now = now_ms();
        let req = ApprovalRequest {
            approval_id: format!("apr-{}", Uuid::new_v4().simple()),
            caller_client_kind: caller,
            scope,
            action: action.to_string(),
            target: clean_target,
            env_tier,
            risk,
            intent_digest,
            summary: clean_summary,
            preview_command: clean_preview,
            decision: ApprovalDecision::Pending,
            created_at: now,
            expires_at: now + DEFAULT_APPROVAL_TTL_MS,
            decided_at: None,
            decided_by: None,
        };
        self.storage.upsert_approval(&req)?;
        Ok(req)
    }

    /// Records a local user's approval decision. `McpAgent` is unconditionally forbidden.
    pub fn decide_approval(
        &self,
        decider: ClientKind,
        approval_id: &str,
        approve: bool,
    ) -> Result<ApprovalRequest, RpcError> {
        if !decider.can_decide_approvals() {
            return Err(RpcError::unauthorized(
                "mcp-agent is never authorized to approve or deny approval requests",
            ));
        }

        let mut req = self
            .storage
            .get_approval(approval_id)?
            .ok_or_else(|| RpcError::not_found(format!("approval `{approval_id}` not found")))?;

        let now = now_ms();
        if now > req.expires_at {
            req.decision = ApprovalDecision::Expired;
            self.storage.upsert_approval(&req)?;
            return Err(RpcError::conflict(format!(
                "approval `{approval_id}` has expired"
            )));
        }

        if req.decision != ApprovalDecision::Pending {
            return Err(RpcError::conflict(format!(
                "approval `{approval_id}` already decided as {:?}",
                req.decision
            )));
        }

        req.decision = if approve {
            ApprovalDecision::Approved
        } else {
            ApprovalDecision::Denied
        };
        req.decided_at = Some(now);
        req.decided_by = Some(decider);
        self.storage.upsert_approval(&req)?;
        Ok(req)
    }

    /// Verifies that `approval_id` exists, is `Approved`, unexpired, and matches `expected_digest`.
    pub fn verify_approval(
        &self,
        approval_id: Option<&str>,
        expected_digest: &str,
    ) -> Result<bool, RpcError> {
        let Some(id) = approval_id else {
            return Ok(false);
        };
        let Some(mut req) = self.storage.get_approval(id)? else {
            return Ok(false);
        };

        let now = now_ms();
        if now > req.expires_at {
            if req.decision == ApprovalDecision::Pending {
                req.decision = ApprovalDecision::Expired;
                let _ = self.storage.upsert_approval(&req);
            }
            return Ok(false);
        }

        Ok(req.decision == ApprovalDecision::Approved && req.intent_digest == expected_digest)
    }

    pub fn list_approvals(&self, pending_only: bool) -> Result<Vec<ApprovalRequest>, RpcError> {
        self.storage.list_approvals(pending_only)
    }
}
