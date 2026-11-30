use std::path::Path;
use std::sync::Mutex;

use kova_protocol::rpc::{ClientKind, RpcError};
use kova_protocol::scope::{
    ArtifactRecord, ConnectionHealth, ConnectionRecord, EnvTier, WorkspaceRecord, WorktreeRecord,
};
use kova_protocol::security::{ApprovalDecision, ApprovalRequest, RiskLevel};
use kova_protocol::telemetry::AuditRecord;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::platform::process::ProcessLease;

/// SQLite WAL-backed durable state store for `kovad`.
pub struct KernelStorage {
    conn: Mutex<Connection>,
}

impl KernelStorage {
    /// Opens or initializes `$KOVA_HOME/state.db` in WAL mode with all v2 tables.
    pub fn open(db_path: &Path) -> Result<Self, RpcError> {
        if let Some(parent) = db_path.parent() {
            crate::platform::ensure_private_dir(parent)
                .map_err(|e| RpcError::internal(format!("failed creating db dir: {e}")))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| RpcError::internal(format!("failed opening SQLite state.db: {e}")))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| RpcError::internal(format!("failed configuring SQLite pragmas: {e}")))?;

        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.migrate()?;
        Ok(storage)
    }

    fn migrate(&self) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS workspaces (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL UNIQUE,
                opened_at INTEGER NOT NULL,
                last_active_at INTEGER NOT NULL,
                tags_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS worktrees (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                name TEXT NOT NULL,
                branch TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE,
                created_at INTEGER NOT NULL,
                FOREIGN KEY(project_id) REFERENCES workspaces(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS connections (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                driver TEXT NOT NULL,
                env_tier TEXT NOT NULL,
                health TEXT NOT NULL,
                config_json TEXT NOT NULL,
                secret_refs_json TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                discovered_from TEXT,
                allow_prod_destructive INTEGER NOT NULL DEFAULT 0,
                mcp_authorized_prod_read INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS artifacts (
                id TEXT PRIMARY KEY,
                scope_json TEXT NOT NULL,
                kind TEXT NOT NULL,
                mime TEXT NOT NULL,
                path TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                producer_op_id TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                metadata_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS module_state (
                module_id TEXT PRIMARY KEY,
                enabled INTEGER NOT NULL,
                config_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS audit_log (
                op_id TEXT PRIMARY KEY,
                timestamp_ms INTEGER NOT NULL,
                actor TEXT NOT NULL,
                client_kind TEXT NOT NULL,
                scope_json TEXT NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL,
                env_tier TEXT NOT NULL,
                risk TEXT NOT NULL,
                status TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                affected_rows INTEGER,
                details TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_log(timestamp_ms DESC);

            CREATE TABLE IF NOT EXISTS approvals (
                approval_id TEXT PRIMARY KEY,
                caller_client_kind TEXT NOT NULL,
                scope_json TEXT NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL,
                env_tier TEXT NOT NULL,
                risk TEXT NOT NULL,
                intent_digest TEXT NOT NULL,
                summary TEXT NOT NULL,
                preview_command TEXT,
                decision TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                decided_at INTEGER,
                decided_by TEXT
            );

            CREATE TABLE IF NOT EXISTS process_leases (
                pid INTEGER PRIMARY KEY,
                pgid_or_job INTEGER NOT NULL,
                start_time_secs INTEGER NOT NULL,
                exe_path TEXT NOT NULL,
                kind TEXT NOT NULL,
                owner_id TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            ",
        )
        .map_err(|e| RpcError::internal(format!("SQLite migration failed: {e}")))?;
        Ok(())
    }

    // --- Workspaces & Worktrees ---

    pub fn upsert_workspace(&self, ws: &WorkspaceRecord) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        let tags = serde_json::to_string(&ws.tags).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT INTO workspaces (id, name, root_path, opened_at, last_active_at, tags_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(root_path) DO UPDATE SET
               name = excluded.name,
               last_active_at = excluded.last_active_at,
               tags_json = excluded.tags_json",
            params![
                ws.id,
                ws.name,
                ws.root_path,
                ws.opened_at as i64,
                ws.last_active_at as i64,
                tags
            ],
        )
        .map_err(|e| RpcError::internal(format!("upsert_workspace failed: {e}")))?;
        Ok(())
    }

    pub fn get_workspace_by_root(
        &self,
        root_path: &str,
    ) -> Result<Option<WorkspaceRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, root_path, opened_at, last_active_at, tags_json FROM workspaces WHERE root_path = ?1",
            params![root_path],
            row_to_workspace,
        )
        .optional()
        .map_err(|e| RpcError::internal(format!("get_workspace_by_root failed: {e}")))
    }

    pub fn get_workspace(&self, id: &str) -> Result<Option<WorkspaceRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, root_path, opened_at, last_active_at, tags_json FROM workspaces WHERE id = ?1",
            params![id],
            row_to_workspace,
        )
        .optional()
        .map_err(|e| RpcError::internal(format!("get_workspace failed: {e}")))
    }

    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id, name, root_path, opened_at, last_active_at, tags_json FROM workspaces ORDER BY last_active_at DESC")
            .map_err(|e| RpcError::internal(format!("list_workspaces prepare: {e}")))?;
        let rows = stmt
            .query_map([], row_to_workspace)
            .map_err(|e| RpcError::internal(format!("list_workspaces query: {e}")))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn delete_workspace(&self, id: &str) -> Result<bool, RpcError> {
        let conn = self.conn.lock().unwrap();
        let n = conn
            .execute("DELETE FROM workspaces WHERE id = ?1", params![id])
            .map_err(|e| RpcError::internal(format!("delete_workspace failed: {e}")))?;
        Ok(n > 0)
    }

    pub fn insert_worktree(&self, wt: &WorktreeRecord) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO worktrees (id, project_id, name, branch, path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                wt.id,
                wt.project_id,
                wt.name,
                wt.branch,
                wt.path,
                wt.created_at as i64
            ],
        )
        .map_err(|e| RpcError::internal(format!("insert_worktree failed: {e}")))?;
        Ok(())
    }

    pub fn list_worktrees(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<WorktreeRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Some(pid) = project_id {
            let mut stmt = conn
                .prepare("SELECT id, project_id, name, branch, path, created_at FROM worktrees WHERE project_id = ?1 ORDER BY created_at DESC")
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let rows = stmt
                .query_map(params![pid], row_to_worktree)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare("SELECT id, project_id, name, branch, path, created_at FROM worktrees ORDER BY created_at DESC")
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let rows = stmt
                .query_map([], row_to_worktree)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
            }
        }
        Ok(out)
    }

    pub fn delete_worktree(&self, id: &str) -> Result<bool, RpcError> {
        let conn = self.conn.lock().unwrap();
        let n = conn
            .execute("DELETE FROM worktrees WHERE id = ?1", params![id])
            .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(n > 0)
    }

    // --- Connections ---

    pub fn upsert_connection(&self, c: &ConnectionRecord) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO connections (
                id, name, driver, env_tier, health, config_json, secret_refs_json,
                tags_json, discovered_from, allow_prod_destructive, mcp_authorized_prod_read,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               driver = excluded.driver,
               env_tier = excluded.env_tier,
               health = excluded.health,
               config_json = excluded.config_json,
               secret_refs_json = excluded.secret_refs_json,
               tags_json = excluded.tags_json,
               discovered_from = excluded.discovered_from,
               allow_prod_destructive = excluded.allow_prod_destructive,
               mcp_authorized_prod_read = excluded.mcp_authorized_prod_read,
               updated_at = excluded.updated_at",
            params![
                c.id,
                c.name,
                c.driver,
                serde_json::to_string(&c.env_tier).unwrap(),
                serde_json::to_string(&c.health).unwrap(),
                serde_json::to_string(&c.config_redacted).unwrap(),
                serde_json::to_string(&c.secret_refs).unwrap(),
                serde_json::to_string(&c.tags).unwrap(),
                c.discovered_from,
                c.allow_prod_destructive as i64,
                c.mcp_authorized_prod_read as i64,
                c.created_at as i64,
                c.updated_at as i64,
            ],
        )
        .map_err(|e| RpcError::internal(format!("upsert_connection failed: {e}")))?;
        Ok(())
    }

    pub fn get_connection(&self, id: &str) -> Result<Option<ConnectionRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, driver, env_tier, health, config_json, secret_refs_json,
                    tags_json, discovered_from, allow_prod_destructive, mcp_authorized_prod_read,
                    created_at, updated_at
             FROM connections WHERE id = ?1",
            params![id],
            row_to_connection,
        )
        .optional()
        .map_err(|e| RpcError::internal(format!("get_connection failed: {e}")))
    }

    pub fn list_connections(&self) -> Result<Vec<ConnectionRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, driver, env_tier, health, config_json, secret_refs_json,
                        tags_json, discovered_from, allow_prod_destructive, mcp_authorized_prod_read,
                        created_at, updated_at
                 FROM connections ORDER BY created_at DESC",
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_connection)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn delete_connection(&self, id: &str) -> Result<bool, RpcError> {
        let conn = self.conn.lock().unwrap();
        let n = conn
            .execute("DELETE FROM connections WHERE id = ?1", params![id])
            .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(n > 0)
    }

    // --- Artifacts ---

    pub fn insert_artifact(&self, a: &ArtifactRecord) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, scope_json, kind, mime, path, size_bytes, producer_op_id, created_at, metadata_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                a.id,
                serde_json::to_string(&a.scope).unwrap(),
                a.kind,
                a.mime,
                a.path,
                a.size_bytes as i64,
                a.producer_op_id,
                a.created_at as i64,
                serde_json::to_string(&a.metadata).unwrap(),
            ],
        )
        .map_err(|e| RpcError::internal(format!("insert_artifact failed: {e}")))?;
        Ok(())
    }

    pub fn get_artifact(&self, id: &str) -> Result<Option<ArtifactRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, scope_json, kind, mime, path, size_bytes, producer_op_id, created_at, metadata_json
             FROM artifacts WHERE id = ?1",
            params![id],
            row_to_artifact,
        )
        .optional()
        .map_err(|e| RpcError::internal(e.to_string()))
    }

    pub fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, scope_json, kind, mime, path, size_bytes, producer_op_id, created_at, metadata_json
                 FROM artifacts ORDER BY created_at DESC LIMIT ?1",
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_artifact)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    // --- Module State ---

    pub fn set_module_enabled(&self, module_id: &str, enabled: bool) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO module_state (module_id, enabled, config_json, updated_at)
             VALUES (?1, ?2, '{}', ?3)
             ON CONFLICT(module_id) DO UPDATE SET enabled = excluded.enabled, updated_at = excluded.updated_at",
            params![module_id, enabled as i64, crate::platform::now_ms() as i64],
        )
        .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(())
    }

    pub fn get_module_enabled(&self, module_id: &str) -> Result<Option<bool>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT enabled FROM module_state WHERE module_id = ?1",
            params![module_id],
            |row| Ok(row.get::<_, i64>(0)? != 0),
        )
        .optional()
        .map_err(|e| RpcError::internal(e.to_string()))
    }

    // --- Audit Log ---

    pub fn insert_audit(&self, rec: &AuditRecord) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO audit_log (
                op_id, timestamp_ms, actor, client_kind, scope_json, action, target,
                env_tier, risk, status, duration_ms, affected_rows, details
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                rec.op_id,
                rec.timestamp_ms as i64,
                rec.actor,
                serde_json::to_string(&rec.client_kind).unwrap(),
                serde_json::to_string(&rec.scope).unwrap(),
                rec.action,
                rec.target,
                serde_json::to_string(&rec.env_tier).unwrap(),
                serde_json::to_string(&rec.risk).unwrap(),
                rec.status,
                rec.duration_ms as i64,
                rec.affected_rows.map(|v| v as i64),
                rec.details,
            ],
        )
        .map_err(|e| RpcError::internal(format!("insert_audit failed: {e}")))?;
        Ok(())
    }

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditRecord>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT op_id, timestamp_ms, actor, client_kind, scope_json, action, target,
                        env_tier, risk, status, duration_ms, affected_rows, details
                 FROM audit_log ORDER BY timestamp_ms DESC LIMIT ?1",
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_audit)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn prune_audit_older_than(&self, cutoff_ms: u64) -> Result<usize, RpcError> {
        let conn = self.conn.lock().unwrap();
        let n = conn
            .execute(
                "DELETE FROM audit_log WHERE timestamp_ms < ?1",
                params![cutoff_ms as i64],
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(n)
    }

    // --- Approvals ---

    pub fn upsert_approval(&self, req: &ApprovalRequest) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO approvals (
                approval_id, caller_client_kind, scope_json, action, target, env_tier, risk,
                intent_digest, summary, preview_command, decision, created_at, expires_at,
                decided_at, decided_by
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(approval_id) DO UPDATE SET
               decision = excluded.decision,
               decided_at = excluded.decided_at,
               decided_by = excluded.decided_by",
            params![
                req.approval_id,
                serde_json::to_string(&req.caller_client_kind).unwrap(),
                serde_json::to_string(&req.scope).unwrap(),
                req.action,
                req.target,
                serde_json::to_string(&req.env_tier).unwrap(),
                serde_json::to_string(&req.risk).unwrap(),
                req.intent_digest,
                req.summary,
                req.preview_command,
                serde_json::to_string(&req.decision).unwrap(),
                req.created_at as i64,
                req.expires_at as i64,
                req.decided_at.map(|v| v as i64),
                req.decided_by.map(|v| serde_json::to_string(&v).unwrap()),
            ],
        )
        .map_err(|e| RpcError::internal(format!("upsert_approval failed: {e}")))?;
        Ok(())
    }

    pub fn get_approval(&self, approval_id: &str) -> Result<Option<ApprovalRequest>, RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT approval_id, caller_client_kind, scope_json, action, target, env_tier, risk,
                    intent_digest, summary, preview_command, decision, created_at, expires_at,
                    decided_at, decided_by
             FROM approvals WHERE approval_id = ?1",
            params![approval_id],
            row_to_approval,
        )
        .optional()
        .map_err(|e| RpcError::internal(e.to_string()))
    }

    pub fn list_approvals(&self, pending_only: bool) -> Result<Vec<ApprovalRequest>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let sql = if pending_only {
            "SELECT approval_id, caller_client_kind, scope_json, action, target, env_tier, risk,
                    intent_digest, summary, preview_command, decision, created_at, expires_at,
                    decided_at, decided_by
             FROM approvals WHERE decision = '\"pending\"' ORDER BY created_at DESC"
        } else {
            "SELECT approval_id, caller_client_kind, scope_json, action, target, env_tier, risk,
                    intent_digest, summary, preview_command, decision, created_at, expires_at,
                    decided_at, decided_by
             FROM approvals ORDER BY created_at DESC LIMIT 100"
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_approval)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    // --- Process Leases ---

    pub fn insert_process_lease(&self, lease: &ProcessLease) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO process_leases (pid, pgid_or_job, start_time_secs, exe_path, kind, owner_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                lease.pid as i64,
                lease.pgid_or_job,
                lease.start_time_secs as i64,
                lease.exe_path,
                lease.kind,
                lease.owner_id,
                lease.created_at as i64,
            ],
        )
        .map_err(|e| RpcError::internal(format!("insert_process_lease failed: {e}")))?;
        Ok(())
    }

    pub fn remove_process_lease(&self, pid: u32) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM process_leases WHERE pid = ?1",
            params![pid as i64],
        )
        .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(())
    }

    pub fn list_process_leases(&self) -> Result<Vec<ProcessLease>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT pid, pgid_or_job, start_time_secs, exe_path, kind, owner_id, created_at FROM process_leases")
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ProcessLease {
                    pid: row.get::<_, i64>(0)? as u32,
                    pgid_or_job: row.get(1)?,
                    start_time_secs: row.get::<_, i64>(2)? as u64,
                    exe_path: row.get(3)?,
                    kind: row.get(4)?,
                    owner_id: row.get(5)?,
                    created_at: row.get::<_, i64>(6)? as u64,
                })
            })
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| RpcError::internal(e.to_string()))?);
        }
        Ok(out)
    }

    // --- Settings ---

    pub fn set_setting(&self, key: &str, value: &Value) -> Result<(), RpcError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![
                key,
                serde_json::to_string(value).unwrap_or_else(|_| "null".into()),
                crate::platform::now_ms() as i64
            ],
        )
        .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<Value>, RpcError> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }
}

fn row_to_workspace(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceRecord> {
    let tags_raw: String = row.get(5)?;
    Ok(WorkspaceRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        opened_at: row.get::<_, i64>(3)? as u64,
        last_active_at: row.get::<_, i64>(4)? as u64,
        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
    })
}

fn row_to_worktree(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorktreeRecord> {
    Ok(WorktreeRecord {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        branch: row.get(3)?,
        path: row.get(4)?,
        created_at: row.get::<_, i64>(5)? as u64,
    })
}

fn row_to_connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionRecord> {
    let env_raw: String = row.get(3)?;
    let health_raw: String = row.get(4)?;
    let cfg_raw: String = row.get(5)?;
    let refs_raw: String = row.get(6)?;
    let tags_raw: String = row.get(7)?;
    Ok(ConnectionRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        driver: row.get(2)?,
        env_tier: serde_json::from_str(&env_raw).unwrap_or(EnvTier::Local),
        health: serde_json::from_str(&health_raw).unwrap_or(ConnectionHealth::Unknown),
        config_redacted: serde_json::from_str(&cfg_raw).unwrap_or_default(),
        secret_refs: serde_json::from_str(&refs_raw).unwrap_or_default(),
        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
        discovered_from: row.get(8)?,
        allow_prod_destructive: row.get::<_, i64>(9)? != 0,
        mcp_authorized_prod_read: row.get::<_, i64>(10)? != 0,
        created_at: row.get::<_, i64>(11)? as u64,
        updated_at: row.get::<_, i64>(12)? as u64,
    })
}

fn row_to_artifact(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactRecord> {
    let scope_raw: String = row.get(1)?;
    let meta_raw: String = row.get(8)?;
    Ok(ArtifactRecord {
        id: row.get(0)?,
        scope: serde_json::from_str(&scope_raw).unwrap_or_default(),
        kind: row.get(2)?,
        mime: row.get(3)?,
        path: row.get(4)?,
        size_bytes: row.get::<_, i64>(5)? as u64,
        producer_op_id: row.get(6)?,
        created_at: row.get::<_, i64>(7)? as u64,
        metadata: serde_json::from_str(&meta_raw).unwrap_or_default(),
    })
}

fn row_to_audit(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditRecord> {
    let ck_raw: String = row.get(3)?;
    let scope_raw: String = row.get(4)?;
    let env_raw: String = row.get(7)?;
    let risk_raw: String = row.get(8)?;
    Ok(AuditRecord {
        op_id: row.get(0)?,
        timestamp_ms: row.get::<_, i64>(1)? as u64,
        actor: row.get(2)?,
        client_kind: serde_json::from_str(&ck_raw).unwrap_or(ClientKind::CliInteractive),
        scope: serde_json::from_str(&scope_raw).unwrap_or_default(),
        action: row.get(5)?,
        target: row.get(6)?,
        env_tier: serde_json::from_str(&env_raw).unwrap_or(EnvTier::Local),
        risk: serde_json::from_str(&risk_raw).unwrap_or(RiskLevel::Read),
        status: row.get(9)?,
        duration_ms: row.get::<_, i64>(10)? as u64,
        affected_rows: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
        details: row.get(12)?,
    })
}

fn row_to_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApprovalRequest> {
    let ck_raw: String = row.get(1)?;
    let scope_raw: String = row.get(2)?;
    let env_raw: String = row.get(5)?;
    let risk_raw: String = row.get(6)?;
    let dec_raw: String = row.get(10)?;
    let dec_by_raw: Option<String> = row.get(14)?;
    Ok(ApprovalRequest {
        approval_id: row.get(0)?,
        caller_client_kind: serde_json::from_str(&ck_raw).unwrap_or(ClientKind::McpAgent),
        scope: serde_json::from_str(&scope_raw).unwrap_or_default(),
        action: row.get(3)?,
        target: row.get(4)?,
        env_tier: serde_json::from_str(&env_raw).unwrap_or(EnvTier::Local),
        risk: serde_json::from_str(&risk_raw).unwrap_or(RiskLevel::Mutate),
        intent_digest: row.get(7)?,
        summary: row.get(8)?,
        preview_command: row.get(9)?,
        decision: serde_json::from_str(&dec_raw).unwrap_or(ApprovalDecision::Pending),
        created_at: row.get::<_, i64>(11)? as u64,
        expires_at: row.get::<_, i64>(12)? as u64,
        decided_at: row.get::<_, Option<i64>>(13)?.map(|v| v as u64),
        decided_by: dec_by_raw.and_then(|s| serde_json::from_str(&s).ok()),
    })
}
