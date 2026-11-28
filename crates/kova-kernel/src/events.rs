use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Running => "running",
            TaskStatus::Succeeded => "succeeded",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "running" => TaskStatus::Running,
            "succeeded" => TaskStatus::Succeeded,
            "cancelled" => TaskStatus::Cancelled,
            _ => TaskStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRunRecord {
    pub run_id: String,
    pub project_id: Option<String>,
    pub module_id: Option<String>,
    pub action_id: Option<String>,
    pub title: String,
    pub command_display: String,
    pub cwd: String,
    pub status: TaskStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub output_tail: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum KernelEvent {
    TaskStarted {
        run: TaskRunRecord,
    },
    TaskOutput {
        #[serde(rename = "runId")]
        run_id: String,
        stream: OutputStream,
        line: String,
        timestamp: String,
    },
    TaskFinished {
        run: TaskRunRecord,
    },
    ProjectFsChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        paths: Vec<String>,
    },
    ModulesReloaded {
        count: usize,
    },
    Notification {
        level: String,
        title: String,
        message: String,
    },
    // ---- M3 Events ----
    PtyOutput {
        #[serde(rename = "sessionId")]
        session_id: String,
        data: String,
    },
    PtyExit {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "exitCode")]
        exit_code: Option<i32>,
    },
    ServiceStatusChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        service: Box<crate::service::ServiceInfo>,
    },
    ServiceLog {
        #[serde(rename = "projectId")]
        project_id: String,
        #[serde(rename = "serviceId")]
        service_id: String,
        stream: OutputStream,
        line: String,
        timestamp: String,
    },
    DiagnosticsUpdated {
        #[serde(rename = "projectId")]
        project_id: Option<String>,
        #[serde(rename = "errorCount")]
        error_count: usize,
        #[serde(rename = "warningCount")]
        warning_count: usize,
        total: usize,
    },
    SerialData {
        port: String,
        timestamp: String,
        text: String,
        hex: String,
        #[serde(rename = "byteCount")]
        byte_count: usize,
        samples: Vec<crate::hardware::WaveformSample>,
    },
    SerialStatusChanged {
        port: String,
        status: String,
        message: Option<String>,
    },
    // ---- M4 Events ----
    McpActivity {
        method: String,
        #[serde(rename = "totalRequests")]
        total_requests: u64,
        #[serde(rename = "activeClients")]
        active_clients: usize,
        timestamp: String,
    },
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<KernelEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn emit(&self, event: KernelEvent) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<KernelEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(4096)
    }
}
