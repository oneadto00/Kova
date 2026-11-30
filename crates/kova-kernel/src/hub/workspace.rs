use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kova_protocol::rpc::RpcError;
use kova_protocol::scope::{ExecutionScope, WorkspaceRecord, WorktreeRecord};
use kova_protocol::telemetry::KernelEvent;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::storage::KernelStorage;
use crate::telemetry::event_bus::EventBus;

/// Safely resolves a relative path inside `root`, rejecting `..` traversal, absolute segments,
/// null bytes, and symlinks pointing outside `root`.
pub fn resolve_sandboxed_path(root: &Path, relative: &str) -> Result<PathBuf, RpcError> {
    if relative.contains('\0') {
        return Err(RpcError::unauthorized("null byte in path is forbidden"));
    }

    let rel_path = Path::new(relative);
    if rel_path.is_absolute() {
        return Err(RpcError::unauthorized(
            "absolute path escapes workspace sandbox",
        ));
    }

    for comp in rel_path.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RpcError::unauthorized(
                    "path traversal outside workspace sandbox is forbidden",
                ));
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }

    let canonical_root = std::fs::canonicalize(root)
        .map_err(|e| RpcError::not_found(format!("workspace root unavailable: {e}")))?;
    let joined = canonical_root.join(rel_path);
    let canonical_target = std::fs::canonicalize(&joined)
        .map_err(|e| RpcError::not_found(format!("path not found: {e}")))?;

    if !canonical_target.starts_with(&canonical_root) {
        return Err(RpcError::unauthorized(
            "resolved symlink escapes workspace sandbox",
        ));
    }

    Ok(canonical_target)
}

struct ActiveWatcher {
    _watcher: RecommendedWatcher,
    stop_handle: tokio::task::JoinHandle<()>,
}

/// Manages `Project`, `Worktree`, and `Global` scopes plus debounced file watchers.
pub struct WorkspaceHub {
    storage: Arc<KernelStorage>,
    event_bus: Arc<EventBus>,
    watchers: Mutex<HashMap<String, ActiveWatcher>>,
}

impl WorkspaceHub {
    pub fn new(storage: Arc<KernelStorage>, event_bus: Arc<EventBus>) -> Self {
        Self {
            storage,
            event_bus,
            watchers: Mutex::new(HashMap::new()),
        }
    }

    /// Registers or re-opens a local project workspace and starts a debounced file watcher.
    pub fn open_workspace(
        &self,
        path: &Path,
        tags: Vec<String>,
    ) -> Result<WorkspaceRecord, RpcError> {
        let canonical = std::fs::canonicalize(path).map_err(|e| {
            RpcError::invalid_params(format!("invalid workspace path `{}`: {e}", path.display()))
        })?;
        if !canonical.is_dir() {
            return Err(RpcError::invalid_params(format!(
                "workspace path `{}` is not a directory",
                canonical.display()
            )));
        }

        let root_str = canonical.to_string_lossy().into_owned();
        let now = now_ms();
        let record = if let Some(mut existing) = self.storage.get_workspace_by_root(&root_str)? {
            existing.last_active_at = now;
            if !tags.is_empty() {
                existing.tags = tags;
            }
            self.storage.upsert_workspace(&existing)?;
            existing
        } else {
            let name = canonical
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string();
            let ws = WorkspaceRecord {
                id: format!("ws-{}", Uuid::new_v4().simple()),
                name,
                root_path: root_str,
                opened_at: now,
                last_active_at: now,
                tags,
            };
            self.storage.upsert_workspace(&ws)?;
            ws
        };

        self.ensure_watcher(&record);
        Ok(record)
    }

    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>, RpcError> {
        self.storage.list_workspaces()
    }

    pub fn get_workspace(&self, id: &str) -> Result<Option<WorkspaceRecord>, RpcError> {
        self.storage.get_workspace(id)
    }

    pub fn remove_workspace(&self, id: &str) -> Result<bool, RpcError> {
        if let Some(active) = self.watchers.lock().unwrap().remove(id) {
            active.stop_handle.abort();
        }
        self.storage.delete_workspace(id)
    }

    pub fn add_worktree(
        &self,
        project_id: &str,
        name: &str,
        branch: &str,
        path: &Path,
    ) -> Result<WorktreeRecord, RpcError> {
        if self.storage.get_workspace(project_id)?.is_none() {
            return Err(RpcError::not_found(format!(
                "project workspace `{project_id}` not found"
            )));
        }
        let canonical = std::fs::canonicalize(path)
            .map_err(|e| RpcError::invalid_params(format!("invalid worktree path: {e}")))?;
        let wt = WorktreeRecord {
            id: format!("wt-{}", Uuid::new_v4().simple()),
            project_id: project_id.to_string(),
            name: name.to_string(),
            branch: branch.to_string(),
            path: canonical.to_string_lossy().into_owned(),
            created_at: now_ms(),
        };
        self.storage.insert_worktree(&wt)?;
        Ok(wt)
    }

    pub fn list_worktrees(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<WorktreeRecord>, RpcError> {
        self.storage.list_worktrees(project_id)
    }

    pub fn remove_worktree(&self, id: &str) -> Result<bool, RpcError> {
        self.storage.delete_worktree(id)
    }

    /// Resolves the root directory corresponding to an `ExecutionScope`, if applicable.
    pub fn resolve_scope_dir(&self, scope: &ExecutionScope) -> Result<Option<PathBuf>, RpcError> {
        match scope {
            ExecutionScope::Project { project_id } => {
                let ws = self.storage.get_workspace(project_id)?.ok_or_else(|| {
                    RpcError::not_found(format!("workspace `{project_id}` not found"))
                })?;
                Ok(Some(PathBuf::from(ws.root_path)))
            }
            ExecutionScope::Worktree {
                project_id,
                worktree_id,
            } => {
                let wts = self.storage.list_worktrees(Some(project_id))?;
                let wt = wts
                    .into_iter()
                    .find(|w| w.id == *worktree_id)
                    .ok_or_else(|| {
                        RpcError::not_found(format!("worktree `{worktree_id}` not found"))
                    })?;
                Ok(Some(PathBuf::from(wt.path)))
            }
            ExecutionScope::Global { cwd } => Ok(cwd.as_ref().map(PathBuf::from)),
        }
    }

    pub fn shutdown_watchers(&self) {
        let mut guard = self.watchers.lock().unwrap();
        for (_, active) in guard.drain() {
            active.stop_handle.abort();
        }
    }

    fn ensure_watcher(&self, ws: &WorkspaceRecord) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let mut guard = self.watchers.lock().unwrap();
        if guard.contains_key(&ws.id) {
            return;
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<String>>();
        let watcher_res = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(ev) = res {
                let paths: Vec<String> = ev
                    .paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                if !paths.is_empty() {
                    let _ = tx.send(paths);
                }
            }
        });

        let Ok(mut watcher) = watcher_res else {
            return;
        };

        if watcher
            .watch(Path::new(&ws.root_path), RecursiveMode::Recursive)
            .is_err()
        {
            return;
        }

        let ws_id = ws.id.clone();
        let bus = Arc::clone(&self.event_bus);
        let stop_handle = handle.spawn(async move {
            let mut pending: HashSet<String> = HashSet::new();
            while let Some(paths) = rx.recv().await {
                pending.extend(paths);
                // 250ms debounce window
                tokio::time::sleep(Duration::from_millis(250)).await;
                while let Ok(more) = rx.try_recv() {
                    pending.extend(more);
                }
                let mut changed: Vec<String> = pending.drain().collect();
                changed.sort();
                if !changed.is_empty() {
                    bus.emit(
                        ExecutionScope::Project {
                            project_id: ws_id.clone(),
                        },
                        KernelEvent::WorkspaceChanged {
                            workspace_id: ws_id.clone(),
                            changed_paths: changed,
                        },
                    );
                }
            }
        });

        guard.insert(
            ws.id.clone(),
            ActiveWatcher {
                _watcher: watcher,
                stop_handle,
            },
        );
    }
}
