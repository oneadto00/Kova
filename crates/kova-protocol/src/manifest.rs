use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dag::{DependencyEdge, HealthProbe};
use crate::rpc::RpcId;
use crate::scope::{EnvTier, ExecutionScope};
use crate::security::{Capability, RiskLevel};
use crate::telemetry::{DiagnosticSeverity, RemediationTier, RemediationVerifyAction};

/// Three-tier module runtime model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModuleRuntimeTier {
    L1Declarative,
    L2QuickJs,
    L3Sidecar,
}

/// Runtime tuning and entry point configuration for L2/L3 modules.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleRuntimeConfig {
    /// Relative script path (L2) or executable/interpreter path (L3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Fixed command arguments passed to L3 sidecar executable (vectorized, never shell-concatenated).
    #[serde(default)]
    pub args: Vec<String>,
    /// Idle TTL in seconds before L3 sidecar is gracefully reaped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_ttl_secs: Option<u64>,
    /// Memory ceiling in MiB for L2 QuickJS sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    /// Execution timeout in milliseconds for L2/L3 invocations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Maximum automatic restarts allowed for crashed L3 sidecars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_restarts: Option<u32>,
}

/// Vectorized command template used by L1 declarative tasks, checks, and remediators.
/// Placeholders like `{{input.name}}` are substituted per-argument without invoking a shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandTemplate {
    pub exe: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Extension point 1: Workspace fingerprint detector rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectorContribution {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub file_patterns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_regex: Option<String>,
    #[serde(default = "default_confidence")]
    pub confidence: f32,
}

fn default_confidence() -> f32 {
    0.8
}

/// Result of running module detectors against a workspace directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionMatch {
    pub module_id: String,
    pub detector_id: String,
    pub confidence: f32,
    pub evidence: Vec<String>,
}

/// Extension point 2: Service topology contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceContribution {
    pub id: String,
    pub name: String,
    pub exe: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_probe: Option<HealthProbe>,
    #[serde(default)]
    pub depends_on: Vec<DependencyEdge>,
}

/// Extension point 3: Action or multi-step pipeline task contribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskContribution {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_read_risk")]
    pub risk: RiskLevel,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandTemplate>,
    #[serde(default)]
    pub pipeline_steps: Vec<CommandTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
}

fn default_read_risk() -> RiskLevel {
    RiskLevel::Read
}

/// Extension point 4: Test suite or operational check adapter contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckContribution {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub failed_only_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
}

/// Extension point 5: Interactive database / data query driver contribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryDriverContribution {
    pub driver_id: String,
    pub display_name: String,
    #[serde(default)]
    pub supports_transactions: bool,
    #[serde(default)]
    pub supports_explain: bool,
    #[serde(default)]
    pub auth_schema: Value,
}

/// Extension point 6a: Read-only file/artifact previewer outputting Render IR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewerContribution {
    pub id: String,
    #[serde(default)]
    pub mime_types: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    pub handler: String,
}

/// Extension point 6b: Zero-worktree-pollution differ outputting Render IR DiffView.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DifferContribution {
    pub id: String,
    #[serde(default)]
    pub mime_types: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    pub handler: String,
}

/// Extension point 7a: Structured diagnostic parser rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticRuleContribution {
    pub id: String,
    pub name: String,
    pub pattern: String,
    pub severity: DiagnosticSeverity,
    pub summary_template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_id: Option<String>,
}

/// Extension point 7b: R1/R2/R3 remediation generator/executor contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediatorContribution {
    pub id: String,
    pub title: String,
    pub description: String,
    pub tier: RemediationTier,
    pub risk: RiskLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
    #[serde(default)]
    pub verify_action: RemediationVerifyAction,
}

/// Extension point 8: Dynamically exposed namespaced MCP tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolContribution {
    pub name: String,
    pub description: String,
    #[serde(default = "default_read_risk")]
    pub risk: RiskLevel,
    #[serde(default)]
    pub input_schema: Value,
    pub handler: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_bytes: Option<usize>,
}

/// All 8 standard extension points declarable in `module.toml` / `module.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleContributions {
    #[serde(default)]
    pub detectors: Vec<DetectorContribution>,
    #[serde(default)]
    pub services: Vec<ServiceContribution>,
    #[serde(default)]
    pub tasks: Vec<TaskContribution>,
    #[serde(default)]
    pub checks: Vec<CheckContribution>,
    #[serde(default)]
    pub query_drivers: Vec<QueryDriverContribution>,
    #[serde(default)]
    pub previewers: Vec<PreviewerContribution>,
    #[serde(default)]
    pub differs: Vec<DifferContribution>,
    #[serde(default)]
    pub diagnostics: Vec<DiagnosticRuleContribution>,
    #[serde(default)]
    pub remediators: Vec<RemediatorContribution>,
    #[serde(default)]
    pub mcp_tools: Vec<McpToolContribution>,
}

/// Module manifest parsed from `module.toml` or `module.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub runtime: ModuleRuntimeTier,
    #[serde(default)]
    pub runtime_config: ModuleRuntimeConfig,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub contributions: ModuleContributions,
}

/// Runtime inspection summary of a discovered module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInfo {
    pub manifest: ModuleManifest,
    pub enabled: bool,
    pub root_dir: String,
    pub running_sidecar: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// L3 Sidecar `initialize` request parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarInitParams {
    pub module_id: String,
    pub protocol_version: String,
    pub module_dir: String,
    pub capabilities: Vec<Capability>,
}

/// L3 Sidecar `initialize` response payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarInitResult {
    pub module_id: String,
    pub version: String,
    #[serde(default)]
    pub methods: Vec<String>,
}

/// L3 Sidecar `invoke` request parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarInvokeParams {
    pub method: String,
    pub scope: ExecutionScope,
    #[serde(default)]
    pub params: Value,
    pub env_tier: EnvTier,
    pub risk: RiskLevel,
}

/// L3 Sidecar `stream.cancel` request parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCancelParams {
    pub request_id: RpcId,
}

/// L3 Sidecar `health` response payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarHealthResult {
    pub healthy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}
