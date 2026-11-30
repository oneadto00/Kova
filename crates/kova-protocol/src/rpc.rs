use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::telemetry::EventEnvelope;

/// Wire protocol version negotiated during `ClientHello` / `ServerHello`.
pub const PROTOCOL_VERSION: &str = "2.0";

/// Trust classification of a connected thin client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientKind {
    /// Local Tauri desktop shell capable of showing trusted approval modals.
    DesktopTrusted,
    /// Local interactive CLI connected to a user terminal.
    CliInteractive,
    /// External AI agent connecting via MCP stdio adapter; never permitted to self-approve.
    McpAgent,
}

impl ClientKind {
    /// Returns true if this client kind is allowed to decide approval requests.
    pub fn can_decide_approvals(self) -> bool {
        matches!(self, Self::DesktopTrusted | Self::CliInteractive)
    }

    /// Returns a stable machine-readable label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DesktopTrusted => "desktop-trusted",
            Self::CliInteractive => "cli-interactive",
            Self::McpAgent => "mcp-agent",
        }
    }
}

/// Client handshake frame sent immediately after establishing an IPC connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientHello {
    pub client_kind: ClientKind,
    pub protocol_version: String,
    pub pid: u32,
}

/// Server handshake response frame acknowledging connection and daemon identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerHello {
    pub daemon_version: String,
    pub daemon_pid: u32,
    pub session_id: String,
}

/// Unified RPC error categories across daemon, CLI, desktop, and MCP clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RpcErrorCode {
    InvalidParams,
    Unauthorized,
    ApprovalRequired,
    ReadOnlyLocked,
    NotFound,
    Conflict,
    Timeout,
    Internal,
}

impl RpcErrorCode {
    /// Maps Kova RPC error codes to standard JSON-RPC 2.0 numeric codes.
    pub fn jsonrpc_code(self) -> i64 {
        match self {
            Self::InvalidParams => -32602,
            Self::Unauthorized => -32001,
            Self::ApprovalRequired => -32002,
            Self::ReadOnlyLocked => -32003,
            Self::NotFound => -32004,
            Self::Conflict => -32005,
            Self::Timeout => -32006,
            Self::Internal => -32603,
        }
    }
}

/// Structured RPC error payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcError {
    pub code: RpcErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: RpcErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::InvalidParams, msg)
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::Unauthorized, msg)
    }

    pub fn approval_required(msg: impl Into<String>, approval_id: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::ApprovalRequired, msg).with_data(serde_json::json!({
            "approvalId": approval_id.into(),
        }))
    }

    pub fn read_only_locked(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::ReadOnlyLocked, msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::NotFound, msg)
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::Conflict, msg)
    }

    pub fn timeout(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::Timeout, msg)
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::Internal, msg)
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{:?}] {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

/// JSON-RPC 2.0 request/response correlation identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Number(u64),
    String(String),
}

/// JSON-RPC 2.0 request envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: RpcId,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    pub fn new(id: RpcId, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

/// JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: RpcId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: RpcId, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: RpcId, error: RpcError) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Multiplexed local IPC wire frame supporting handshake, RPC, and seq-based event streaming.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", content = "payload", rename_all = "camelCase")]
pub enum IpcFrame {
    Hello(ClientHello),
    Welcome(ServerHello),
    Request(RpcRequest),
    Response(RpcResponse),
    Subscribe {
        #[serde(rename = "fromSeq")]
        from_seq: u64,
    },
    SubscribeAck {
        #[serde(rename = "startSeq")]
        start_seq: u64,
        #[serde(rename = "cursorExpired")]
        cursor_expired: bool,
    },
    Event(EventEnvelope),
    Ping,
    Pong,
}
