use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use kova_protocol::mcp::strip_ansi;
use kova_protocol::scope::ExecutionScope;
use kova_protocol::telemetry::{KernelEvent, LogEntry, LogLevel};

use crate::platform::now_ms;
use crate::security::vault::Redactor;
use crate::telemetry::event_bus::EventBus;

/// Bounded per-scope log ring ceiling: 8 MiB per execution scope.
pub const MAX_LOG_BYTES_PER_SCOPE: usize = 8 * 1024 * 1024;

struct ScopeRing {
    entries: VecDeque<LogEntry>,
    total_bytes: usize,
}

impl ScopeRing {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
        }
    }

    fn push(&mut self, entry: LogEntry, max_bytes: usize) {
        let cost = entry.message.len() + entry.source.len() + 64;
        while self.total_bytes + cost > max_bytes {
            if let Some(old) = self.entries.pop_front() {
                let old_cost = old.message.len() + old.source.len() + 64;
                self.total_bytes = self.total_bytes.saturating_sub(old_cost);
            } else {
                break;
            }
        }
        self.total_bytes += cost;
        self.entries.push_back(entry);
    }
}

/// Thread-safe bounded per-scope log ring with mandatory secret redaction.
pub struct LogRing {
    max_bytes_per_scope: usize,
    scopes: Mutex<HashMap<String, ScopeRing>>,
    redactor: Redactor,
    event_bus: Arc<EventBus>,
}

impl LogRing {
    pub fn new(redactor: Redactor, event_bus: Arc<EventBus>) -> Self {
        Self::with_limit(MAX_LOG_BYTES_PER_SCOPE, redactor, event_bus)
    }

    pub fn with_limit(
        max_bytes_per_scope: usize,
        redactor: Redactor,
        event_bus: Arc<EventBus>,
    ) -> Self {
        Self {
            max_bytes_per_scope,
            scopes: Mutex::new(HashMap::new()),
            redactor,
            event_bus,
        }
    }

    /// Appends a log line after scrubbing all registered secrets via `Redactor`.
    pub fn append(
        &self,
        scope: ExecutionScope,
        source: &str,
        level: LogLevel,
        raw_message: &str,
    ) -> LogEntry {
        let redacted = self.redactor.redact(raw_message);
        let clean_source = self.redactor.redact(source);
        let ts = now_ms();
        let placeholder_entry = LogEntry {
            seq: 0,
            timestamp_ms: ts,
            scope: scope.clone(),
            source: clean_source.clone(),
            level,
            message: redacted.clone(),
        };
        let env = self.event_bus.emit(
            scope.clone(),
            KernelEvent::LogAppended {
                entry: placeholder_entry,
            },
        );
        let entry = LogEntry {
            seq: env.seq,
            timestamp_ms: ts,
            scope: scope.clone(),
            source: clean_source,
            level,
            message: redacted,
        };

        let key = scope.scope_key();
        let mut map = self.scopes.lock().unwrap();
        let ring = map.entry(key).or_insert_with(ScopeRing::new);
        ring.push(entry.clone(), self.max_bytes_per_scope);
        entry
    }

    /// Queries the tail of logs filtered optionally by scope and/or source, with optional ANSI stripping.
    pub fn tail(
        &self,
        scope: Option<&ExecutionScope>,
        source: Option<&str>,
        limit: usize,
        clean_ansi: bool,
    ) -> Vec<LogEntry> {
        let map = self.scopes.lock().unwrap();
        let mut collected: Vec<LogEntry> = Vec::new();

        match scope {
            Some(sc) => {
                if let Some(ring) = map.get(&sc.scope_key()) {
                    for e in &ring.entries {
                        if source.is_none_or(|s| e.source == s) {
                            collected.push(e.clone());
                        }
                    }
                }
            }
            None => {
                for ring in map.values() {
                    for e in &ring.entries {
                        if source.is_none_or(|s| e.source == s) {
                            collected.push(e.clone());
                        }
                    }
                }
                collected.sort_by_key(|e| e.seq);
            }
        }

        if collected.len() > limit {
            let start = collected.len() - limit;
            collected = collected.split_off(start);
        }

        if clean_ansi {
            for e in &mut collected {
                e.message = strip_ansi(&e.message);
            }
        }
        collected
    }
}
