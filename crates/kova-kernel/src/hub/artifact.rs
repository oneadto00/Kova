use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use kova_protocol::rpc::RpcError;
use kova_protocol::scope::{ArtifactRecord, ExecutionScope};
use serde_json::Value;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::storage::KernelStorage;

/// Registry tracking build/query/check/document artifacts and producer lineage.
pub struct ArtifactRegistry {
    storage: Arc<KernelStorage>,
}

impl ArtifactRegistry {
    pub fn new(storage: Arc<KernelStorage>) -> Self {
        Self { storage }
    }

    pub fn register(
        &self,
        scope: ExecutionScope,
        kind: &str,
        mime: &str,
        path: &Path,
        producer_op_id: &str,
        metadata: BTreeMap<String, Value>,
    ) -> Result<ArtifactRecord, RpcError> {
        let canonical = std::fs::canonicalize(path).map_err(|e| {
            RpcError::invalid_params(format!("artifact path `{}` invalid: {e}", path.display()))
        })?;
        let meta = std::fs::metadata(&canonical)
            .map_err(|e| RpcError::internal(format!("artifact metadata read failed: {e}")))?;
        if !meta.is_file() {
            return Err(RpcError::invalid_params(
                "artifact path must be a regular file",
            ));
        }

        let record = ArtifactRecord {
            id: format!("art-{}", Uuid::new_v4().simple()),
            scope,
            kind: kind.to_string(),
            mime: mime.to_string(),
            path: canonical.to_string_lossy().into_owned(),
            size_bytes: meta.len(),
            producer_op_id: producer_op_id.to_string(),
            created_at: now_ms(),
            metadata,
        };
        self.storage.insert_artifact(&record)?;
        Ok(record)
    }

    pub fn get(&self, id: &str) -> Result<Option<ArtifactRecord>, RpcError> {
        self.storage.get_artifact(id)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<ArtifactRecord>, RpcError> {
        self.storage.list_artifacts(limit.clamp(1, 500))
    }
}
