use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use kova_protocol::manifest::{DiagnosticRuleContribution, RemediatorContribution};
use kova_protocol::mcp::strip_ansi;
use kova_protocol::scope::ExecutionScope;
use kova_protocol::telemetry::{
    DiagnosticItem, DiagnosticSeverity, KernelEvent, RemediationAction, RemediationPlan,
};
use regex::Regex;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::platform::now_ms;
use crate::security::vault::Redactor;
use crate::telemetry::event_bus::EventBus;

#[derive(Clone)]
struct CompiledRule {
    module_id: String,
    rule: DiagnosticRuleContribution,
    regex: Regex,
}

/// P4 Diagnostic Bus: zero hardcoded language regexes; dynamically ingests module-registered rules
/// and structured failures with SHA-256 fingerprint deduplication.
pub struct DiagnosticBus {
    items: Mutex<HashMap<String, DiagnosticItem>>,
    fingerprint_index: Mutex<HashMap<String, String>>,
    rules: RwLock<Vec<CompiledRule>>,
    remediators: RwLock<HashMap<String, (String, RemediatorContribution)>>,
    redactor: Redactor,
    event_bus: Arc<EventBus>,
}

impl DiagnosticBus {
    pub fn new(redactor: Redactor, event_bus: Arc<EventBus>) -> Self {
        Self {
            items: Mutex::new(HashMap::new()),
            fingerprint_index: Mutex::new(HashMap::new()),
            rules: RwLock::new(Vec::new()),
            remediators: RwLock::new(HashMap::new()),
            redactor,
            event_bus,
        }
    }

    /// Registers diagnostic rules and remediator templates declared by an enabled module.
    pub fn register_module_contributions(
        &self,
        module_id: &str,
        rules: &[DiagnosticRuleContribution],
        remediators: &[RemediatorContribution],
    ) {
        self.unregister_module(module_id);

        let mut compiled = Vec::new();
        for rule in rules {
            if let Ok(regex) = Regex::new(&rule.pattern) {
                compiled.push(CompiledRule {
                    module_id: module_id.to_string(),
                    rule: rule.clone(),
                    regex,
                });
            }
        }
        self.rules.write().unwrap().extend(compiled);

        let mut rem_guard = self.remediators.write().unwrap();
        for rem in remediators {
            rem_guard.insert(
                format!("{module_id}:{}", rem.id),
                (module_id.to_string(), rem.clone()),
            );
            rem_guard.insert(rem.id.clone(), (module_id.to_string(), rem.clone()));
        }
    }

    /// Removes all rules and remediators belonging to a disabled module.
    pub fn unregister_module(&self, module_id: &str) {
        self.rules
            .write()
            .unwrap()
            .retain(|r| r.module_id != module_id);
        self.remediators
            .write()
            .unwrap()
            .retain(|_, (owner, _)| owner != module_id);
    }

    /// Computes a stable fingerprint for deduplicating recurring diagnostics.
    pub fn compute_fingerprint(
        source: &str,
        summary: &str,
        file_path: Option<&str>,
        line: Option<u32>,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(source.as_bytes());
        hasher.update(b"|");
        hasher.update(summary.trim().as_bytes());
        hasher.update(b"|");
        if let Some(fp) = file_path {
            hasher.update(fp.as_bytes());
        }
        hasher.update(b"|");
        if let Some(l) = line {
            hasher.update(l.to_string().as_bytes());
        }
        hex::encode(&hasher.finalize()[..16])
    }

    /// Scans raw output text against dynamically registered module diagnostic parsers.
    /// Automatically strips ANSI sequences and scrubs registered Vault secrets.
    pub fn ingest_text(
        &self,
        scope: &ExecutionScope,
        source: &str,
        raw_text: &str,
    ) -> Vec<DiagnosticItem> {
        let clean = self.redactor.redact(&strip_ansi(raw_text));
        let rules = self.rules.read().unwrap().clone();
        let mut matched_items = Vec::new();

        for compiled in rules {
            for caps in compiled.regex.captures_iter(&clean) {
                let mut summary = compiled.rule.summary_template.clone();
                if let Some(m0) = caps.get(0) {
                    summary = summary.replace("$0", m0.as_str());
                }
                for idx in 1..caps.len() {
                    if let Some(m) = caps.get(idx) {
                        summary = summary.replace(&format!("${idx}"), m.as_str());
                    }
                }
                let file_path = caps.name("file").map(|m| m.as_str().to_string());
                let line = caps
                    .name("line")
                    .and_then(|m| m.as_str().parse::<u32>().ok());
                let col = caps
                    .name("col")
                    .and_then(|m| m.as_str().parse::<u32>().ok());

                let mut remediations = Vec::new();
                if let Some(rem_id) = &compiled.rule.remediation_id {
                    if let Some(plan) = self.build_remediation_plan(
                        &compiled.module_id,
                        rem_id,
                        file_path.as_deref(),
                        line,
                        col,
                    ) {
                        remediations.push(plan);
                    }
                }

                let item = self.ingest_structured(
                    scope.clone(),
                    compiled.rule.severity,
                    source,
                    &summary,
                    &clean,
                    file_path,
                    line,
                    col,
                    remediations,
                );
                matched_items.push(item);
            }
        }

        matched_items
    }

    /// Directly ingests a normalized diagnostic (from Check failures, PTY non-zero commands,
    /// port conflicts, or L2/L3 modules), deduplicating by fingerprint.
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_structured(
        &self,
        scope: ExecutionScope,
        severity: DiagnosticSeverity,
        source: &str,
        summary: &str,
        snippet: &str,
        file_path: Option<String>,
        line: Option<u32>,
        col: Option<u32>,
        remediations: Vec<RemediationPlan>,
    ) -> DiagnosticItem {
        let clean_summary = self.redactor.redact(&strip_ansi(summary));
        let clean_snippet = self.redactor.redact(&strip_ansi(snippet));
        let fp = Self::compute_fingerprint(source, &clean_summary, file_path.as_deref(), line);
        let now = now_ms();

        let mut items = self.items.lock().unwrap();
        let mut fp_idx = self.fingerprint_index.lock().unwrap();

        let item = if let Some(existing_id) = fp_idx.get(&fp).cloned() {
            if let Some(existing) = items.get_mut(&existing_id) {
                existing.count = existing.count.saturating_add(1);
                existing.last_seen = now;
                existing.resolved = false;
                existing.clean_snippet = clean_snippet;
                for rem in remediations {
                    if !existing.remediations.iter().any(|r| r.id == rem.id) {
                        existing.remediations.push(rem);
                    }
                }
                existing.clone()
            } else {
                let fresh = DiagnosticItem {
                    id: format!("diag-{}", Uuid::new_v4().simple()),
                    fingerprint: fp.clone(),
                    severity,
                    source: source.to_string(),
                    scope: scope.clone(),
                    file_path,
                    line,
                    col,
                    summary: clean_summary,
                    clean_snippet,
                    count: 1,
                    first_seen: now,
                    last_seen: now,
                    resolved: false,
                    remediations,
                };
                fp_idx.insert(fp, fresh.id.clone());
                items.insert(fresh.id.clone(), fresh.clone());
                fresh
            }
        } else {
            let fresh = DiagnosticItem {
                id: format!("diag-{}", Uuid::new_v4().simple()),
                fingerprint: fp.clone(),
                severity,
                source: source.to_string(),
                scope: scope.clone(),
                file_path,
                line,
                col,
                summary: clean_summary,
                clean_snippet,
                count: 1,
                first_seen: now,
                last_seen: now,
                resolved: false,
                remediations,
            };
            fp_idx.insert(fp, fresh.id.clone());
            items.insert(fresh.id.clone(), fresh.clone());
            fresh
        };

        drop(items);
        drop(fp_idx);

        self.event_bus.emit(
            scope,
            KernelEvent::DiagnosticUpserted {
                diagnostic: item.clone(),
            },
        );
        item
    }

    pub fn list(
        &self,
        scope: Option<&ExecutionScope>,
        include_resolved: bool,
    ) -> Vec<DiagnosticItem> {
        let items = self.items.lock().unwrap();
        let mut out: Vec<DiagnosticItem> = items
            .values()
            .filter(|d| include_resolved || !d.resolved)
            .filter(|d| scope.is_none_or(|s| &d.scope == s))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.last_seen));
        out
    }

    pub fn find_remediation(
        &self,
        remediation_id: &str,
    ) -> Option<(DiagnosticItem, RemediationPlan)> {
        let items = self.items.lock().unwrap();
        for diag in items.values() {
            if let Some(plan) = diag.remediations.iter().find(|r| r.id == remediation_id) {
                return Some((diag.clone(), plan.clone()));
            }
        }
        None
    }

    pub fn list_remediations(&self) -> Vec<(String, RemediationPlan)> {
        let items = self.items.lock().unwrap();
        let mut out = Vec::new();
        for diag in items.values() {
            if diag.resolved {
                continue;
            }
            for plan in &diag.remediations {
                out.push((diag.id.clone(), plan.clone()));
            }
        }
        out
    }

    pub fn resolve(&self, diagnostic_id: &str) -> bool {
        let mut items = self.items.lock().unwrap();
        if let Some(item) = items.get_mut(diagnostic_id) {
            item.resolved = true;
            let scope = item.scope.clone();
            drop(items);
            self.event_bus.emit(
                scope,
                KernelEvent::DiagnosticResolved {
                    diagnostic_id: diagnostic_id.to_string(),
                },
            );
            return true;
        }
        false
    }

    fn build_remediation_plan(
        &self,
        module_id: &str,
        rem_id: &str,
        file_path: Option<&str>,
        line: Option<u32>,
        col: Option<u32>,
    ) -> Option<RemediationPlan> {
        let guard = self.remediators.read().unwrap();
        let (owner, rem) = guard
            .get(&format!("{module_id}:{rem_id}"))
            .or_else(|| guard.get(rem_id))?
            .clone();

        let (action, preview) = if let Some(cmd) = &rem.command {
            let preview = if cmd.args.is_empty() {
                cmd.exe.clone()
            } else {
                format!("{} {}", cmd.exe, cmd.args.join(" "))
            };
            (
                RemediationAction::ExecCommand {
                    exe: cmd.exe.clone(),
                    args: cmd.args.clone(),
                    cwd: cmd.cwd.clone(),
                },
                Some(preview),
            )
        } else if let Some(handler) = &rem.handler {
            (
                RemediationAction::ModuleInvoke {
                    module_id: owner.clone(),
                    action: handler.clone(),
                    input: serde_json::Value::Null,
                },
                Some(format!("module:{owner}:{handler}")),
            )
        } else if rem.tier == kova_protocol::telemetry::RemediationTier::R3 {
            if let Some(fp) = file_path {
                let loc = match (line, col) {
                    (Some(l), Some(c)) => format!("{fp}:{l}:{c}"),
                    (Some(l), None) => format!("{fp}:{l}"),
                    _ => fp.to_string(),
                };
                (
                    RemediationAction::OpenInIde {
                        file_path: fp.to_string(),
                        line,
                        col,
                    },
                    Some(format!("open {loc}")),
                )
            } else {
                (
                    RemediationAction::ManualGuide {
                        instructions: rem.description.clone(),
                    },
                    None,
                )
            }
        } else {
            (
                RemediationAction::ManualGuide {
                    instructions: rem.description.clone(),
                },
                None,
            )
        };

        let mut affected = vec![format!("module:{owner}")];
        if let Some(fp) = file_path {
            affected.push(format!("file:{fp}"));
        }

        Some(RemediationPlan {
            id: format!("rem-{owner}-{}", rem.id),
            tier: rem.tier,
            risk: rem.risk,
            title: rem.title,
            description: rem.description,
            preview_command: preview,
            affected_resources: affected,
            action,
            verify_action: rem.verify_action,
        })
    }
}
