use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::rpc::ClientKind;
use crate::scope::{EnvTier, ExecutionScope};
use crate::telemetry::RemediationPlan;

/// Three-level operational risk classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiskLevel {
    Read,
    Mutate,
    Destructive,
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Mutate => "mutate",
            Self::Destructive => "destructive",
        }
    }
}

/// Capabilities that modules must explicitly declare in `module.toml` and pass host intersection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    FsRead,
    FsWriteScoped,
    ExecRegistered,
    ExecArbitrary,
    ServiceRegister,
    QueryDriver,
    NetLocal,
    NetExternal,
    SecretUse,
    McpExpose,
}

/// Lifecycle status of a gated approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Pending,
    Approved,
    Denied,
    Expired,
}

/// Unforgeable approval intent persisted in SQLite and bound to caller/target/intent digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub caller_client_kind: ClientKind,
    pub scope: ExecutionScope,
    pub action: String,
    pub target: String,
    pub env_tier: EnvTier,
    pub risk: RiskLevel,
    pub intent_digest: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_command: Option<String>,
    pub decision: ApprovalDecision,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<ClientKind>,
}

/// Network proxy operating mode managed by P5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyMode {
    #[default]
    System,
    Manual,
    Direct,
}

/// Kernel-managed network, proxy, and package registry mirror policy.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPolicy {
    pub proxy_mode: ProxyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks5_proxy: Option<String>,
    #[serde(default)]
    pub no_proxy: Vec<String>,
    #[serde(default)]
    pub mirrors: BTreeMap<String, String>,
}

/// Result of OS-aware host toolchain discovery, with reserved portable runtime hook and R1 guide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainStatus {
    pub tool: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_remediation: Option<RemediationPlan>,
}
