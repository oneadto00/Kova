use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum KernelError {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("execution error: {0}")]
    Execution(String),

    #[error("module error: {0}")]
    Module(String),

    #[error("cancelled: {0}")]
    Cancelled(String),

    #[error("internal error: {0}")]
    Internal(String),
}

pub type KernelResult<T> = Result<T, KernelError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
}

impl From<&KernelError> for ErrorPayload {
    fn from(err: &KernelError) -> Self {
        let code = match err {
            KernelError::NotFound(_) => "not_found",
            KernelError::InvalidInput(_) => "invalid_input",
            KernelError::Io(_) => "io_error",
            KernelError::Storage(_) => "storage_error",
            KernelError::Execution(_) => "execution_error",
            KernelError::Module(_) => "module_error",
            KernelError::Cancelled(_) => "cancelled",
            KernelError::Internal(_) => "internal_error",
        };
        Self {
            code: code.to_string(),
            message: err.to_string(),
        }
    }
}

impl From<KernelError> for String {
    fn from(err: KernelError) -> Self {
        let payload = ErrorPayload::from(&err);
        serde_json::to_string(&payload).unwrap_or_else(|_| err.to_string())
    }
}
