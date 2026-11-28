use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;
use uuid::Uuid;

use crate::error::{KernelError, KernelResult};
use crate::events::{TaskRunRecord, TaskStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub created_at: String,
    pub last_opened_at: String,
    pub pinned: bool,
}

pub struct Storage {
    conn: Mutex<Connection>,
}

impl Storage {
    pub fn open(db_path: &Path) -> KernelResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| KernelError::Storage(format!("failed to open {}: {e}", db_path.display())))?;

        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL,
                last_opened_at TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS module_state (
                module_id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (module_id, project_id, key)
            );

            CREATE TABLE IF NOT EXISTS task_runs (
                run_id TEXT PRIMARY KEY,
                project_id TEXT,
                module_id TEXT,
                action_id TEXT,
                title TEXT NOT NULL,
                command_display TEXT NOT NULL,
                cwd TEXT NOT NULL,
                status TEXT NOT NULL,
                exit_code INTEGER,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                output_tail TEXT NOT NULL DEFAULT '',
                started_at TEXT NOT NULL,
                finished_at TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_task_runs_started
                ON task_runs (started_at DESC);

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| KernelError::Storage(format!("schema migration failed: {e}")))?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert_project(&self, root_path: &str, name: &str) -> KernelResult<ProjectRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;

        let existing: Option<ProjectRecord> = conn
            .query_row(
                "SELECT id, name, root_path, created_at, last_opened_at, pinned FROM projects WHERE root_path = ?1",
                params![root_path],
                |row| {
                    Ok(ProjectRecord {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        root_path: row.get(2)?,
                        created_at: row.get(3)?,
                        last_opened_at: row.get(4)?,
                        pinned: row.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))?;

        if let Some(mut proj) = existing {
            conn.execute(
                "UPDATE projects SET name = ?1, last_opened_at = ?2 WHERE id = ?3",
                params![name, now, proj.id],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
            proj.name = name.to_string();
            proj.last_opened_at = now;
            return Ok(proj);
        }

        let record = ProjectRecord {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            root_path: root_path.to_string(),
            created_at: now.clone(),
            last_opened_at: now,
            pinned: false,
        };

        conn.execute(
            "INSERT INTO projects (id, name, root_path, created_at, last_opened_at, pinned) VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![
                record.id,
                record.name,
                record.root_path,
                record.created_at,
                record.last_opened_at
            ],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;

        Ok(record)
    }

    pub fn get_project(&self, id: &str) -> KernelResult<Option<ProjectRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;

        conn.query_row(
            "SELECT id, name, root_path, created_at, last_opened_at, pinned FROM projects WHERE id = ?1",
            params![id],
            |row| {
                Ok(ProjectRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    root_path: row.get(2)?,
                    created_at: row.get(3)?,
                    last_opened_at: row.get(4)?,
                    pinned: row.get::<_, i64>(5)? != 0,
                })
            },
        )
        .optional()
        .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn list_projects(&self) -> KernelResult<Vec<ProjectRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, name, root_path, created_at, last_opened_at, pinned
                 FROM projects ORDER BY pinned DESC, last_opened_at DESC",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(ProjectRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    root_path: row.get(2)?,
                    created_at: row.get(3)?,
                    last_opened_at: row.get(4)?,
                    pinned: row.get::<_, i64>(5)? != 0,
                })
            })
            .map_err(|e| KernelError::Storage(e.to_string()))?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| KernelError::Storage(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn remove_project(&self, id: &str) -> KernelResult<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let affected = conn
            .execute("DELETE FROM projects WHERE id = ?1", params![id])
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(affected > 0)
    }

    pub fn save_task_run(&self, run: &TaskRunRecord) -> KernelResult<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;

        conn.execute(
            "INSERT OR REPLACE INTO task_runs
             (run_id, project_id, module_id, action_id, title, command_display, cwd, status, exit_code, duration_ms, output_tail, started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                run.run_id,
                run.project_id,
                run.module_id,
                run.action_id,
                run.title,
                run.command_display,
                run.cwd,
                run.status.as_str(),
                run.exit_code,
                run.duration_ms as i64,
                run.output_tail,
                run.started_at,
                run.finished_at
            ],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;

        // Keep history tidy: retain latest 300 runs
        let _ = conn.execute(
            "DELETE FROM task_runs WHERE run_id NOT IN (SELECT run_id FROM task_runs ORDER BY started_at DESC LIMIT 300)",
            [],
        );
        Ok(())
    }

    pub fn list_task_runs(
        &self,
        project_id: Option<&str>,
        limit: usize,
    ) -> KernelResult<Vec<TaskRunRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let lim = limit.clamp(1, 300) as i64;

        let mut out = Vec::new();
        if let Some(pid) = project_id {
            let mut stmt = conn
                .prepare(
                    "SELECT run_id, project_id, module_id, action_id, title, command_display, cwd, status, exit_code, duration_ms, output_tail, started_at, finished_at
                     FROM task_runs WHERE project_id = ?1 OR project_id IS NULL ORDER BY started_at DESC LIMIT ?2",
                )
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params![pid, lim], row_to_task_run)
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| KernelError::Storage(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT run_id, project_id, module_id, action_id, title, command_display, cwd, status, exit_code, duration_ms, output_tail, started_at, finished_at
                     FROM task_runs ORDER BY started_at DESC LIMIT ?1",
                )
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params![lim], row_to_task_run)
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| KernelError::Storage(e.to_string()))?);
            }
        }
        Ok(out)
    }

    pub fn get_module_state(
        &self,
        module_id: &str,
        project_id: &str,
        key: &str,
    ) -> KernelResult<Option<Value>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM module_state WHERE module_id = ?1 AND project_id = ?2 AND key = ?3",
                params![module_id, project_id, key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))?;

        match raw {
            Some(s) => serde_json::from_str(&s)
                .map(Some)
                .map_err(|e| KernelError::Storage(e.to_string())),
            None => Ok(None),
        }
    }

    pub fn set_module_state(
        &self,
        module_id: &str,
        project_id: &str,
        key: &str,
        value: &Value,
    ) -> KernelResult<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(value).map_err(|e| KernelError::Storage(e.to_string()))?;
        conn.execute(
            "INSERT OR REPLACE INTO module_state (module_id, project_id, key, value_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![module_id, project_id, key, json, now],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> KernelResult<Option<Value>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        match raw {
            Some(s) => serde_json::from_str(&s)
                .map(Some)
                .map_err(|e| KernelError::Storage(e.to_string())),
            None => Ok(None),
        }
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> KernelResult<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| KernelError::Storage("storage lock poisoned".into()))?;
        let json = serde_json::to_string(value).map_err(|e| KernelError::Storage(e.to_string()))?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value_json) VALUES (?1, ?2)",
            params![key, json],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }
}

fn row_to_task_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRunRecord> {
    let status_str: String = row.get(7)?;
    Ok(TaskRunRecord {
        run_id: row.get(0)?,
        project_id: row.get(1)?,
        module_id: row.get(2)?,
        action_id: row.get(3)?,
        title: row.get(4)?,
        command_display: row.get(5)?,
        cwd: row.get(6)?,
        status: TaskStatus::from_db(&status_str),
        exit_code: row.get(8)?,
        duration_ms: row.get::<_, i64>(9)?.max(0) as u64,
        output_tail: row.get(10)?,
        started_at: row.get(11)?,
        finished_at: row.get(12)?,
    })
}
