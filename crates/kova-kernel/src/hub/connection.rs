use std::collections::BTreeMap;
use std::sync::Arc;

use kova_protocol::rpc::RpcError;
use kova_protocol::scope::{ConnectionHealth, ConnectionRecord, EnvTier};
use serde_json::Value;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::security::vault::Redactor;
use crate::storage::KernelStorage;

/// Input specification for adding a database or remote service connection.
#[derive(Debug, Clone)]
pub struct ConnectionCreateInput {
    pub id: Option<String>,
    pub name: String,
    pub driver: String,
    pub env_tier: EnvTier,
    pub config: BTreeMap<String, Value>,
    pub secret_refs: Vec<String>,
    pub tags: Vec<String>,
    pub discovered_from: Option<String>,
    pub allow_prod_destructive: bool,
    pub mcp_authorized_prod_read: bool,
}

/// First-class `Connection` registry storing environment-tiered connection metadata without plaintext secrets.
pub struct ConnectionRegistry {
    storage: Arc<KernelStorage>,
    redactor: Redactor,
}

impl ConnectionRegistry {
    pub fn new(storage: Arc<KernelStorage>, redactor: Redactor) -> Self {
        Self { storage, redactor }
    }

    pub fn add(&self, input: ConnectionCreateInput) -> Result<ConnectionRecord, RpcError> {
        if input.name.trim().is_empty() || input.driver.trim().is_empty() {
            return Err(RpcError::invalid_params(
                "connection name and driver must be non-empty",
            ));
        }

        // Scrub any sensitive config values (including nested objects) before persistence.
        let mut config_redacted = BTreeMap::new();
        for (k, v) in input.config {
            config_redacted.insert(k.clone(), scrub_config_value(&k, v, &self.redactor));
        }

        let now = now_ms();
        let rec = ConnectionRecord {
            id: input
                .id
                .unwrap_or_else(|| format!("conn-{}", Uuid::new_v4().simple())),
            name: input.name,
            driver: input.driver,
            env_tier: input.env_tier,
            health: ConnectionHealth::Unknown,
            config_redacted,
            secret_refs: input.secret_refs,
            tags: input.tags,
            discovered_from: input.discovered_from,
            allow_prod_destructive: input.allow_prod_destructive,
            mcp_authorized_prod_read: input.mcp_authorized_prod_read,
            created_at: now,
            updated_at: now,
        };
        self.storage.upsert_connection(&rec)?;
        Ok(rec)
    }

    pub fn get(&self, id: &str) -> Result<Option<ConnectionRecord>, RpcError> {
        self.storage.get_connection(id)
    }

    pub fn list(&self) -> Result<Vec<ConnectionRecord>, RpcError> {
        self.storage.list_connections()
    }

    pub fn update_health(
        &self,
        id: &str,
        health: ConnectionHealth,
    ) -> Result<ConnectionRecord, RpcError> {
        let mut conn = self
            .storage
            .get_connection(id)?
            .ok_or_else(|| RpcError::not_found(format!("connection `{id}` not found")))?;
        conn.health = health;
        conn.updated_at = now_ms();
        self.storage.upsert_connection(&conn)?;
        Ok(conn)
    }

    pub fn remove(&self, id: &str) -> Result<bool, RpcError> {
        self.storage.delete_connection(id)
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("password")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("passphrase")
        || lower.contains("private_key")
        || lower.contains("privatekey")
}

fn scrub_config_value(key: &str, value: Value, redactor: &Redactor) -> Value {
    if is_sensitive_key(key) {
        let as_str = value.as_str().unwrap_or("");
        if as_str.starts_with("${secret:") && as_str.ends_with('}') {
            return value;
        }
        return Value::String("[REDACTED]".to_string());
    }
    match value {
        Value::Object(map) => {
            let scrubbed = map
                .into_iter()
                .map(|(k, v)| (k.clone(), scrub_config_value(&k, v, redactor)))
                .collect();
            Value::Object(scrubbed)
        }
        Value::Array(arr) => Value::Array(
            arr.into_iter()
                .map(|v| scrub_config_value("", v, redactor))
                .collect(),
        ),
        other => redactor.redact_json(&other),
    }
}
