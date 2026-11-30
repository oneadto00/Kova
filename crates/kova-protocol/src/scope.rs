use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Three-mode execution scope: project, isolated git worktree, or project-less global mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExecutionScope {
    Project {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Worktree {
        #[serde(rename = "projectId")]
        project_id: String,
        #[serde(rename = "worktreeId")]
        worktree_id: String,
    },
    Global {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
}

impl ExecutionScope {
    pub fn global() -> Self {
        Self::Global { cwd: None }
    }

    /// Canonical key string for indexing per-scope resources such as bounded log rings.
    pub fn scope_key(&self) -> String {
        match self {
            Self::Project { project_id } => format!("project:{project_id}"),
            Self::Worktree {
                project_id,
                worktree_id,
            } => format!("worktree:{project_id}:{worktree_id}"),
            Self::Global { cwd } => match cwd {
                Some(dir) => format!("global:{dir}"),
                None => "global".to_string(),
            },
        }
    }
}

impl Default for ExecutionScope {
    fn default() -> Self {
        Self::global()
    }
}

/// Four-tier environment classification enforced by the kernel Safety Gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvTier {
    Local,
    Dev,
    Staging,
    Prod,
}

impl EnvTier {
    /// Returns true if the environment defaults to read-only protection.
    pub fn is_read_only_default(self) -> bool {
        matches!(self, Self::Staging | Self::Prod)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Dev => "dev",
            Self::Staging => "staging",
            Self::Prod => "prod",
        }
    }
}

/// Health status for registered connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionHealth {
    Unknown,
    Healthy,
    Unreachable,
}

/// Registered local project workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub opened_at: u64,
    pub last_active_at: u64,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Parallel isolated worktree associated with a project workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRecord {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub branch: String,
    pub path: String,
    pub created_at: u64,
}

/// First-class database / remote service connection metadata.
/// Never stores plaintext credentials; secrets live in Vault and are referenced via `secret_refs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRecord {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub env_tier: EnvTier,
    pub health: ConnectionHealth,
    #[serde(default)]
    pub config_redacted: BTreeMap<String, Value>,
    #[serde(default)]
    pub secret_refs: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_from: Option<String>,
    #[serde(default)]
    pub allow_prod_destructive: bool,
    #[serde(default)]
    pub mcp_authorized_prod_read: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

/// Tracked output artifact produced by jobs, checks, queries, or modules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRecord {
    pub id: String,
    pub scope: ExecutionScope,
    pub kind: String,
    pub mime: String,
    pub path: String,
    pub size_bytes: u64,
    pub producer_op_id: String,
    pub created_at: u64,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
}
