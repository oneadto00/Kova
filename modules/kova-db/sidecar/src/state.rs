use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kova_protocol::rpc::RpcError;
use kova_protocol::session::{DataTableColumn, DataTablePage};
use serde_json::Value;

/// Stored full result set for cursor-based `query.fetch_page` pagination.
#[derive(Debug, Clone)]
pub struct CachedResultSet {
    pub columns: Vec<DataTableColumn>,
    pub rows: Vec<Vec<Value>>,
    pub total_hint: Option<u64>,
}

impl CachedResultSet {
    pub fn slice_page(&self, offset: usize, page_size: usize) -> DataTablePage {
        let size = page_size.clamp(1, 1000);
        let start = offset.min(self.rows.len());
        let end = (start + size).min(self.rows.len());
        let slice = self.rows[start..end].to_vec();
        let has_more = end < self.rows.len();
        DataTablePage {
            columns: self.columns.clone(),
            rows: slice,
            next_cursor: if has_more {
                Some(end.to_string())
            } else {
                None
            },
            total_hint: self.total_hint.or(Some(self.rows.len() as u64)),
            truncated: has_more,
        }
    }
}

/// Active cancellation handle registered per in-flight `executionId`.
pub enum CancelHandle {
    Sqlite(rusqlite::InterruptHandle),
    Postgres(tokio_postgres::CancelToken),
}

/// Shared runtime state held by the long-lived `kova-db-sidecar` process.
pub struct SidecarState {
    /// Persistent per-session SQLite connections preserving explicit transactions (`BEGIN`/`COMMIT`/`ROLLBACK`).
    pub sqlite_sessions: Mutex<HashMap<String, Arc<Mutex<rusqlite::Connection>>>>,
    /// Persistent per-session PostgreSQL clients preserving explicit transactions.
    pub pg_sessions: tokio::sync::Mutex<HashMap<String, Arc<tokio_postgres::Client>>>,
    /// Persistent per-session MySQL connections preserving explicit transactions.
    pub mysql_sessions:
        tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<mysql_async::Conn>>>>,
    /// Cached tabular results for cursor pagination (`query.fetch_page`).
    pub executions: Mutex<HashMap<String, CachedResultSet>>,
    /// Active cancellation handles for `query.cancel`.
    pub active_cancels: Mutex<HashMap<String, CancelHandle>>,
}

impl SidecarState {
    pub fn new() -> Self {
        Self {
            sqlite_sessions: Mutex::new(HashMap::new()),
            pg_sessions: tokio::sync::Mutex::new(HashMap::new()),
            mysql_sessions: tokio::sync::Mutex::new(HashMap::new()),
            executions: Mutex::new(HashMap::new()),
            active_cancels: Mutex::new(HashMap::new()),
        }
    }

    pub fn store_execution(&self, execution_id: String, set: CachedResultSet) {
        let mut guard = self.executions.lock().unwrap();
        // Bound in-memory cache to 64 recent executions so memory stays compact.
        if guard.len() >= 64 {
            if let Some(oldest_key) = guard.keys().next().cloned() {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(execution_id, set);
    }

    pub fn fetch_page(
        &self,
        execution_id: &str,
        cursor: Option<&str>,
        page_size: usize,
    ) -> Result<DataTablePage, RpcError> {
        let guard = self.executions.lock().unwrap();
        let set = guard.get(execution_id).ok_or_else(|| {
            RpcError::not_found(format!(
                "execution `{execution_id}` not found in pagination cache"
            ))
        })?;
        let offset = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
        Ok(set.slice_page(offset, page_size))
    }

    pub fn register_cancel(&self, execution_id: &str, handle: CancelHandle) {
        self.active_cancels
            .lock()
            .unwrap()
            .insert(execution_id.to_string(), handle);
    }

    pub fn clear_cancel(&self, execution_id: &str) {
        self.active_cancels.lock().unwrap().remove(execution_id);
    }

    pub async fn cancel_execution(&self, execution_id: &str) -> bool {
        let handle = self.active_cancels.lock().unwrap().remove(execution_id);
        match handle {
            Some(CancelHandle::Sqlite(h)) => {
                h.interrupt();
                true
            }
            Some(CancelHandle::Postgres(tok)) => {
                let _ = tok.cancel_query(tokio_postgres::NoTls).await;
                true
            }
            None => false,
        }
    }
}
