use chrono::{DateTime, Utc};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent};

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".DS_Store",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub relative_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOverviewSummary {
    pub entries: Vec<FileEntry>,
    pub has_git: bool,
    pub total_top_entries: usize,
}

pub fn resolve_project_path(root: &Path, rel: &str) -> KernelResult<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(root.to_path_buf());
    }
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute() {
        return Ok(rel_path.to_path_buf());
    }
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir if !clean.pop() => {
                return Err(KernelError::InvalidInput(format!(
                    "relative path escapes project root: {rel}"
                )));
            }
            _ => {}
        }
    }
    Ok(root.join(clean))
}

pub fn exists(root: &Path, rel: &str) -> bool {
    resolve_project_path(root, rel)
        .map(|p| p.exists())
        .unwrap_or(false)
}

pub fn read_text(root: &Path, rel: &str, max_bytes: usize) -> KernelResult<String> {
    let full = resolve_project_path(root, rel)?;
    let bytes = fs::read(&full)?;
    let slice = if bytes.len() > max_bytes {
        &bytes[..max_bytes]
    } else {
        &bytes[..]
    };
    Ok(String::from_utf8_lossy(slice).into_owned())
}

pub fn write_text(root: &Path, rel: &str, content: &str) -> KernelResult<()> {
    let full = resolve_project_path(root, rel)?;
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(full, content)?;
    Ok(())
}

pub fn remove_file(root: &Path, rel: &str) -> KernelResult<()> {
    let full = resolve_project_path(root, rel)?;
    if full.is_dir() {
        fs::remove_dir_all(full)?;
    } else if full.exists() {
        fs::remove_file(full)?;
    }
    Ok(())
}

pub fn list_dir(root: &Path, rel: &str, include_hidden: bool) -> KernelResult<Vec<FileEntry>> {
    let target = resolve_project_path(root, rel)?;
    if !target.is_dir() {
        return Err(KernelError::NotFound(format!(
            "directory not found: {}",
            target.display()
        )));
    }

    let mut entries = Vec::new();
    for item in fs::read_dir(&target)? {
        let entry = match item {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !include_hidden && name.starts_with('.') {
            continue;
        }
        if name == ".DS_Store" {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let full_path = entry.path();
        let relative_path = full_path
            .strip_prefix(root)
            .unwrap_or(&full_path)
            .to_string_lossy()
            .replace('\\', "/");
        let modified_at = meta
            .modified()
            .ok()
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339());
        entries.push(FileEntry {
            name,
            relative_path,
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified_at,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

pub fn summarize_project(root: &Path) -> KernelResult<ProjectOverviewSummary> {
    let all = list_dir(root, ".", true)?;
    let has_git = root.join(".git").exists();
    let visible: Vec<FileEntry> = all
        .into_iter()
        .filter(|e| e.name != ".git" && e.name != ".DS_Store")
        .collect();
    let total_top_entries = visible.len();
    Ok(ProjectOverviewSummary {
        entries: visible.into_iter().take(120).collect(),
        has_git,
        total_top_entries,
    })
}

struct ActiveWatcher {
    _project_id: String,
    _watcher: RecommendedWatcher,
    stop_tx: mpsc::Sender<()>,
}

pub struct ProjectWatcherManager {
    events: EventBus,
    active: Mutex<Option<ActiveWatcher>>,
}

impl ProjectWatcherManager {
    pub fn new(events: EventBus) -> Self {
        Self {
            events,
            active: Mutex::new(None),
        }
    }

    pub fn watch_project(&self, project_id: String, root: PathBuf) {
        let mut guard = match self.active.lock() {
            Ok(g) => g,
            Err(_) => return,
        };

        if let Some(prev) = guard.take() {
            let _ = prev.stop_tx.send(());
        }

        let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let mut watcher = match notify::recommended_watcher(move |res| {
            let _ = raw_tx.send(res);
        }) {
            Ok(w) => w,
            Err(_) => return,
        };

        if watcher.watch(&root, RecursiveMode::Recursive).is_err() {
            return;
        }

        let events = self.events.clone();
        let pid = project_id.clone();
        let root_clone = root.clone();

        std::thread::spawn(move || {
            let mut pending: HashSet<String> = HashSet::new();
            let mut last_event: Option<Instant> = None;

            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                match raw_rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(Ok(ev)) => {
                        for p in ev.paths {
                            let rel = p
                                .strip_prefix(&root_clone)
                                .unwrap_or(&p)
                                .to_string_lossy()
                                .replace('\\', "/");
                            if should_notify_path(&rel) {
                                pending.insert(rel);
                                last_event = Some(Instant::now());
                            }
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(ts) = last_event {
                            if ts.elapsed() >= Duration::from_millis(250) && !pending.is_empty() {
                                let paths: Vec<String> = pending.drain().take(40).collect();
                                last_event = None;
                                events.emit(KernelEvent::ProjectFsChanged {
                                    project_id: pid.clone(),
                                    paths,
                                });
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        *guard = Some(ActiveWatcher {
            _project_id: project_id,
            _watcher: watcher,
            stop_tx,
        });
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(prev) = guard.take() {
                let _ = prev.stop_tx.send(());
            }
        }
    }
}

fn should_notify_path(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    // Always observe key Git state files so commits/checkouts/pulls auto-refresh topology
    if rel == ".git/HEAD"
        || rel == ".git/index"
        || rel.starts_with(".git/refs/")
        || rel == ".git/MERGE_HEAD"
        || rel == ".git/packed-refs"
    {
        return true;
    }
    for part in rel.split('/') {
        if IGNORED_DIRS.contains(&part) {
            return false;
        }
    }
    true
}
