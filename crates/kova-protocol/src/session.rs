use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scope::{EnvTier, ExecutionScope};

/// Request parameters for spawning a persistent daemon-owned PTY session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyCreateReq {
    #[serde(default)]
    pub scope: ExecutionScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
    /// When true, bypasses temporary ZDOTDIR shell integration completely.
    #[serde(default)]
    pub raw_pty: bool,
}

fn default_cols() -> u16 {
    120
}

fn default_rows() -> u16 {
    36
}

/// Summary metadata of an active or exited PTY session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtySessionInfo {
    pub session_id: String,
    pub scope: ExecutionScope,
    pub title: String,
    pub shell: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub running: bool,
    pub raw_pty: bool,
    pub created_at: u64,
}

/// Authoritative VT screen grid snapshot maintained by `kovad` so UI reconnects never corrupt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyGridSnapshot {
    pub session_id: String,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub alt_screen: bool,
    pub lines: Vec<String>,
    pub scrollback_lines: Vec<String>,
}

/// Command boundary block extracted via OSC 133 / OSC 7 shell integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyCommandBlock {
    pub id: String,
    pub session_id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    pub clean_output: String,
}

/// Access mode for an interactive Query Session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuerySessionMode {
    ReadOnly,
    ReadWrite,
}

/// Transaction state tracked by a Query Session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TxState {
    Idle,
    Active,
    Aborted,
}

/// Explicit transaction control operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TxOp {
    Begin,
    Commit,
    Rollback,
}

/// Active Query Session descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuerySessionInfo {
    pub session_id: String,
    pub connection_id: String,
    pub driver: String,
    pub env_tier: EnvTier,
    pub mode: QuerySessionMode,
    pub tx_state: TxState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_expires_at: Option<u64>,
    pub created_at: u64,
}

/// Hierarchical object browser node (database, schema, table, column, index, key prefix, etc.).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaNode {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub has_children: bool,
    #[serde(default)]
    pub metadata: Value,
}

/// Execution guardrails injected by the kernel Query Session engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryExecOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default = "default_read_only_guard")]
    pub read_only_guard: bool,
}

fn default_read_only_guard() -> bool {
    true
}

impl Default for QueryExecOpts {
    fn default() -> Self {
        Self {
            max_rows: Some(200),
            timeout_ms: Some(30_000),
            read_only_guard: true,
        }
    }
}

/// Request payload for `query.execute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryExecReq {
    pub session_id: String,
    pub statement: String,
    #[serde(default)]
    pub params: Vec<Value>,
    #[serde(default)]
    pub opts: QueryExecOpts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

/// Column definition inside a `DataTablePage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTableColumn {
    pub name: String,
    pub data_type: String,
    #[serde(default = "default_nullable")]
    pub nullable: bool,
}

fn default_nullable() -> bool {
    true
}

/// Paginated tabular result set shared by Query Sessions, CSV/XLSX previews, and Render IR.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTablePage {
    pub columns: Vec<DataTableColumn>,
    pub rows: Vec<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_hint: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
}

/// Handle returned by `query.execute` with first page or pending approval metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryExecHandle {
    pub execution_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected_rows: Option<u64>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_page: Option<DataTablePage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

/// Export format for `query.export_artifact`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Csv,
    Json,
    Parquet,
    Markdown,
}
