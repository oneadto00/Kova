use kova_protocol::rpc::RpcError;
use thiserror::Error;

/// Errors returned by `kova-ipc` transport, framing, handshake, and client calls.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("IPC serialization/protocol error: {0}")]
    Protocol(String),

    #[error("RPC error: {0}")]
    Rpc(#[from] RpcError),

    #[error("IPC handshake failed: {0}")]
    HandshakeFailed(String),

    #[error("IPC connection closed")]
    Disconnected,

    #[error("IPC operation timed out: {0}")]
    Timeout(String),

    #[error("Failed to auto-spawn kovad: {0}")]
    SpawnFailed(String),
}
