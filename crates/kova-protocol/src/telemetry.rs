use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dag::{PipelineRun, ServiceRuntimeStatus, TestReport};
use crate::rpc::ClientKind;
use crate::scope::{EnvTier, ExecutionScope};
use crate::security::{ApprovalDecision, ApprovalRequest, RiskLevel};
use crate::session::PtyCommandBlock;

/// Severity of a normalized diagnostic item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// Three-tier remediation classification: R1 runtime self-heal, R2 deterministic tool fix, R3 IDE/MCP handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemediationTier {
    R1,
    R2,
    R3,
}

/// Concrete executable action performed by a remediation plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemediationAction {
    ExecCommand {
        exe: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    KillPortOwner {
        port: u16,
    },
    StartService {
        #[serde(rename = "serviceId")]
        service_id: String,
    },
    RestartService {
        #[serde(rename = "serviceId")]
        service_id: String,
    },
    OpenInIde {
        #[serde(rename = "filePath")]
        file_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        col: Option<u32>,
    },
    ModuleInvoke {
        #[serde(rename = "moduleId")]
        module_id: String,
        action: String,
        #[serde(default)]
        input: Value,
    },
    ManualGuide {
        instructions: String,
    },
}

/// Post-remediation automatic verification action.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemediationVerifyAction {
    #[default]
    None,
    ProbeService {
        #[serde(rename = "serviceId")]
        service_id: String,
    },
    RerunCheck {
        #[serde(rename = "checkId")]
        check_id: String,
        #[serde(default, rename = "failedOnly")]
        failed_only: bool,
    },
    RunCommand {
        exe: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    CheckPortFree {
        port: u16,
    },
}

/// Candidate remediation attached to a diagnostic item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationPlan {
    pub id: String,
    pub tier: RemediationTier,
    pub risk: RiskLevel,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_command: Option<String>,
    #[serde(default)]
    pub affected_resources: Vec<String>,
    pub action: RemediationAction,
    #[serde(default)]
    pub verify_action: RemediationVerifyAction,
}

/// Deduplicated structured diagnostic normalized by P4 Diagnostic Bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticItem {
    pub id: String,
    pub fingerprint: String,
    pub severity: DiagnosticSeverity,
    pub source: String,
    #[serde(default)]
    pub scope: ExecutionScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    pub summary: String,
    pub clean_snippet: String,
    pub count: u32,
    pub first_seen: u64,
    pub last_seen: u64,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub remediations: Vec<RemediationPlan>,
}

/// Log entry severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Redacted log record stored inside the bounded per-scope ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub scope: ExecutionScope,
    pub source: String,
    pub level: LogLevel,
    pub message: String,
}

/// Immutable redacted audit entry written by P5 Audit Logger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub op_id: String,
    pub timestamp_ms: u64,
    pub actor: String,
    pub client_kind: ClientKind,
    pub scope: ExecutionScope,
    pub action: String,
    pub target: String,
    pub env_tier: EnvTier,
    pub risk: RiskLevel,
    pub status: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected_rows: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

/// Domain events broadcast on the monotonic kernel event bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KernelEvent {
    ServiceStateChanged {
        status: ServiceRuntimeStatus,
    },
    PipelineUpdated {
        run: PipelineRun,
    },
    CheckCompleted {
        report: TestReport,
    },
    LogAppended {
        entry: LogEntry,
    },
    DiagnosticUpserted {
        diagnostic: DiagnosticItem,
    },
    DiagnosticResolved {
        #[serde(rename = "diagnosticId")]
        diagnostic_id: String,
    },
    PtyOutput {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "dataBase64")]
        data_base64: String,
    },
    PtyCommandFinished {
        block: PtyCommandBlock,
    },
    PtyExited {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "exitCode")]
        exit_code: Option<i32>,
    },
    ApprovalCreated {
        request: ApprovalRequest,
    },
    ApprovalDecided {
        #[serde(rename = "approvalId")]
        approval_id: String,
        decision: ApprovalDecision,
    },
    WorkspaceChanged {
        #[serde(rename = "workspaceId")]
        workspace_id: String,
        #[serde(rename = "changedPaths")]
        changed_paths: Vec<String>,
    },
    ModuleStateChanged {
        #[serde(rename = "moduleId")]
        module_id: String,
        enabled: bool,
    },
    DaemonShuttingDown,
}

/// Monotonically sequenced event envelope delivered to subscribed thin clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub scope: ExecutionScope,
    pub payload: KernelEvent,
}
