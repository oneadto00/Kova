use std::sync::Arc;

use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::security::RiskLevel;
use kova_protocol::telemetry::AuditRecord;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::security::vault::Redactor;
use crate::storage::KernelStorage;

/// Rolling audit retention period (30 days in milliseconds).
pub const AUDIT_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Immutable redacted audit logger persisting high-trust execution records to SQLite.
pub struct AuditLogger {
    storage: Arc<KernelStorage>,
    redactor: Redactor,
}

impl AuditLogger {
    pub fn new(storage: Arc<KernelStorage>, redactor: Redactor) -> Self {
        Self { storage, redactor }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        actor: &str,
        client_kind: ClientKind,
        scope: ExecutionScope,
        action: &str,
        target: &str,
        env_tier: EnvTier,
        risk: RiskLevel,
        status: &str,
        duration_ms: u64,
        affected_rows: Option<u64>,
        details: Option<&str>,
    ) -> Result<AuditRecord, RpcError> {
        let rec = AuditRecord {
            op_id: format!("op-{}", Uuid::new_v4().simple()),
            timestamp_ms: now_ms(),
            actor: self.redactor.redact(actor),
            client_kind,
            scope,
            action: self.redactor.redact(action),
            target: self.redactor.redact(target),
            env_tier,
            risk,
            status: self.redactor.redact(status),
            duration_ms,
            affected_rows,
            details: details.map(|d| self.redactor.redact(d)),
        };
        self.storage.insert_audit(&rec)?;
        Ok(rec)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<AuditRecord>, RpcError> {
        self.storage.list_audit(limit.clamp(1, 1000))
    }

    pub fn prune_expired(&self) -> Result<usize, RpcError> {
        let cutoff = now_ms().saturating_sub(AUDIT_RETENTION_MS);
        self.storage.prune_audit_older_than(cutoff)
    }
}
