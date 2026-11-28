use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

use crate::events::{EventBus, KernelEvent};

const MAX_DIAGNOSTICS: usize = 500;
const STREAM_CONTEXT_LINES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticItem {
    pub id: String,
    pub fingerprint: String,
    pub project_id: Option<String>,
    pub source: String, // "service" | "task" | "terminal"
    pub service_id: Option<String>,
    pub severity: DiagnosticSeverity,
    pub file_path: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub message: String,
    pub raw_snippet: String,
    pub count: u32,
    pub first_seen: String,
    pub last_seen: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsSummary {
    pub error_count: usize,
    pub warning_count: usize,
    pub total: usize,
}

#[derive(Debug, Clone)]
pub struct ParsedDiagnostic {
    pub severity: DiagnosticSeverity,
    pub file_path: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub message: String,
    pub raw_snippet: String,
}

/// Strips ANSI CSI/OSC/ESC control sequences and stray non-printable control chars,
/// returning clean human- and AI-readable text.
pub fn strip_ansi(input: &str) -> String {
    static ANSI_RE: OnceLock<Regex> = OnceLock::new();
    let re = ANSI_RE.get_or_init(|| {
        Regex::new(
            r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1bP[^\x1b]*\x1b\\|\x1b[@-Z\\\-_]|\x1b[()#][0-9A-Za-z]",
        )
        .expect("valid ANSI regex")
    });

    let no_esc = re.replace_all(input, "");
    let mut out = String::with_capacity(no_esc.len());
    for ch in no_esc.chars() {
        match ch {
            '\n' | '\t' => out.push(ch),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[derive(Default)]
struct StreamParseState {
    recent_lines: VecDeque<String>,
    pending_rust: Option<(DiagnosticSeverity, String, Vec<String>, usize)>,
    pending_python_frames: Vec<(String, u32, String)>,
    pending_java: Option<(String, Vec<String>, usize)>,
    pending_go_panic: Option<(String, Vec<String>, usize)>,
    pending_esbuild: Option<(String, Vec<String>, usize)>,
    pending_eslint_file: Option<String>,
}

struct DiagnosticPatterns {
    rust_header: Regex,
    rust_loc: Regex,
    rust_short: Regex,
    ts_paren: Regex,
    ts_colon: Regex,
    vite_esbuild_err: Regex,
    vite_loc: Regex,
    eslint_line: Regex,
    eslint_file_header: Regex,
    python_frame: Regex,
    python_exc: Regex,
    gcc_clang: Regex,
    java_javac: Regex,
    java_exc: Regex,
    java_frame: Regex,
    go_compile: Regex,
    go_panic: Regex,
    go_frame: Regex,
    js_runtime_err: Regex,
    js_stack_frame: Regex,
}

fn patterns() -> &'static DiagnosticPatterns {
    static PATS: OnceLock<DiagnosticPatterns> = OnceLock::new();
    PATS.get_or_init(|| DiagnosticPatterns {
        rust_header: Regex::new(
            r"^(error(?:\[E\d+\])?|warning(?:\([^)]+\))?):\s+(.+)$",
        )
        .unwrap(),
        rust_loc: Regex::new(r"^\s*-->\s+(.+?):(\d+):(\d+)\s*$").unwrap(),
        rust_short: Regex::new(
            r"^((?:[A-Za-z]:)?[^:\r\n]+?\.rs):(\d+):(\d+):\s+(error|warning)(?:\[[^\]]+\])?:\s+(.+)$",
        )
        .unwrap(),
        ts_paren: Regex::new(
            r"^((?:[A-Za-z]:)?[^(\r\n]+?\.(?:ts|tsx|js|jsx|mts|cts|mjs|cjs|vue|svelte))\((\d+),(\d+)\):\s+(error|warning)\s+(TS\d+:\s*.+)$",
        )
        .unwrap(),
        ts_colon: Regex::new(
            r"^((?:[A-Za-z]:)?[^:\r\n]+?\.(?:ts|tsx|js|jsx|mts|cts|mjs|cjs|vue|svelte)):(\d+):(\d+)\s*-\s*(error|warning)\s+(TS\d+:\s*.+)$",
        )
        .unwrap(),
        vite_esbuild_err: Regex::new(r"^(?:✘\s*\[ERROR\]|\[vite\]\s*(?:Internal server error:)?|ERROR\s+in)\s*(.+)$").unwrap(),
        vite_loc: Regex::new(
            r"^\s*(?:file:\s*)?((?:[A-Za-z]:)?[^\s:]+\.(?:ts|tsx|js|jsx|mts|cts|mjs|cjs|vue|svelte|css|scss|json)):(\d+):(\d+):?\s*$",
        )
        .unwrap(),
        eslint_line: Regex::new(
            r"^\s+(\d+):(\d+)\s+(error|warning)\s+(.+?)(?:\s{2,}(\S+))?$",
        )
        .unwrap(),
        eslint_file_header: Regex::new(
            r"^((?:[A-Za-z]:)?(?:\/|\\|\.?\.?\/)?[^\s]+\.(?:ts|tsx|js|jsx|mts|cts|mjs|cjs|vue|svelte))$",
        )
        .unwrap(),
        python_frame: Regex::new(r#"^\s*File "([^"]+)", line (\d+)(?:, in .+)?$"#).unwrap(),
        python_exc: Regex::new(
            r"^([A-Za-z_][A-Za-z0-9_.]*(?:Error|Exception|Warning|Interrupt))(?::\s*(.*))?$",
        )
        .unwrap(),
        gcc_clang: Regex::new(
            r"^((?:[A-Za-z]:)?[^:\r\n]+?\.(?:c|h|cc|cpp|cxx|hpp|hh|ino|S|s|cu|m|mm)):(\d+)(?::(\d+))?:\s*(fatal error|error|warning):\s*(.+)$",
        )
        .unwrap(),
        java_javac: Regex::new(
            r"^((?:[A-Za-z]:)?[^:\r\n]+?\.java):(\d+):\s*(error|warning):\s*(.+)$",
        )
        .unwrap(),
        java_exc: Regex::new(
            r#"^(?:Exception in thread "[^"]+"\s+)?([a-zA-Z0-9_.$]+(?:Exception|Error))(?::\s*(.*))?$"#,
        )
        .unwrap(),
        java_frame: Regex::new(
            r"^\s*at\s+[\w.$<>]+\(([^():]+\.java):(\d+)\)$",
        )
        .unwrap(),
        go_compile: Regex::new(
            r"^(?:\./)?((?:[A-Za-z]:)?[^\s:]+\.go):(\d+)(?::(\d+))?:\s*(.+)$",
        )
        .unwrap(),
        go_panic: Regex::new(r"^panic:\s*(.+)$").unwrap(),
        go_frame: Regex::new(
            r"^\s+((?:[A-Za-z]:)?[^\s:]+\.go):(\d+)(?:\s+\+0x[0-9a-f]+)?$",
        )
        .unwrap(),
        js_runtime_err: Regex::new(
            r"^((?:Syntax|Type|Reference|Range|URI|Eval|Aggregate)?Error):\s*(.+)$",
        )
        .unwrap(),
        js_stack_frame: Regex::new(
            r"^\s*at\s+(?:.*?\()?((?:[A-Za-z]:)?[^\s():]+\.(?:ts|tsx|js|jsx|mjs|cjs|vue|svelte)):(\d+):(\d+)\)?$",
        )
        .unwrap(),
    })
}

fn is_rust_summary_noise(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    lower.starts_with("aborting due to")
        || lower.starts_with("could not compile")
        || lower.contains("generated ") && lower.contains(" warning")
        || lower.starts_with("for more information about this error")
}

impl StreamParseState {
    fn feed_line(&mut self, raw_line: &str) -> Vec<ParsedDiagnostic> {
        let cleaned = strip_ansi(raw_line);
        let line = cleaned.trim_end();
        if line.trim().is_empty() {
            return Vec::new();
        }

        self.recent_lines.push_back(line.to_string());
        while self.recent_lines.len() > STREAM_CONTEXT_LINES {
            self.recent_lines.pop_front();
        }

        let pats = patterns();
        let mut out = Vec::new();

        // 1. Resolve pending Rust `error[...]: msg` waiting for `--> file:line:col`
        if let Some((sev, msg, mut snippet, age)) = self.pending_rust.take() {
            if let Some(caps) = pats.rust_loc.captures(line) {
                snippet.push(line.to_string());
                out.push(ParsedDiagnostic {
                    severity: sev,
                    file_path: Some(caps[1].trim().to_string()),
                    line: caps[2].parse().ok(),
                    col: caps[3].parse().ok(),
                    message: msg,
                    raw_snippet: snippet.join("\n"),
                });
                return out;
            } else if age < 3 {
                snippet.push(line.to_string());
                self.pending_rust = Some((sev, msg, snippet, age + 1));
            }
        }

        // 2. Resolve pending Java exception waiting for first `at ... (Foo.java:line)`
        if let Some((msg, mut snippet, age)) = self.pending_java.take() {
            if let Some(caps) = pats.java_frame.captures(line) {
                snippet.push(line.to_string());
                out.push(ParsedDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    file_path: Some(caps[1].trim().to_string()),
                    line: caps[2].parse().ok(),
                    col: None,
                    message: msg,
                    raw_snippet: snippet.join("\n"),
                });
                return out;
            } else if age < 4 && line.trim_start().starts_with("at ") {
                snippet.push(line.to_string());
                self.pending_java = Some((msg, snippet, age + 1));
            }
        }

        // 3. Resolve pending Go panic waiting for `.go:line` stack frame
        if let Some((msg, mut snippet, age)) = self.pending_go_panic.take() {
            if let Some(caps) = pats.go_frame.captures(line) {
                let fp = caps[1].trim().to_string();
                snippet.push(line.to_string());
                // Skip Go runtime internals if possible
                if fp.contains("/runtime/panic.go") && age < 6 {
                    self.pending_go_panic = Some((msg, snippet, age + 1));
                } else {
                    out.push(ParsedDiagnostic {
                        severity: DiagnosticSeverity::Error,
                        file_path: Some(fp),
                        line: caps[2].parse().ok(),
                        col: None,
                        message: format!("panic: {msg}"),
                        raw_snippet: snippet.join("\n"),
                    });
                    return out;
                }
            } else if age < 8 {
                snippet.push(line.to_string());
                self.pending_go_panic = Some((msg, snippet, age + 1));
            }
        }

        // 4. Resolve pending Vite / esbuild / JS runtime error waiting for location line
        if let Some((msg, mut snippet, age)) = self.pending_esbuild.take() {
            if let Some(caps) = pats
                .vite_loc
                .captures(line)
                .or_else(|| pats.js_stack_frame.captures(line))
            {
                snippet.push(line.to_string());
                out.push(ParsedDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    file_path: Some(caps[1].trim().to_string()),
                    line: caps[2].parse().ok(),
                    col: caps[3].parse().ok(),
                    message: msg,
                    raw_snippet: snippet.join("\n"),
                });
                return out;
            } else if age < 4 {
                snippet.push(line.to_string());
                self.pending_esbuild = Some((msg, snippet, age + 1));
            }
        }

        // 5. Python traceback frames + final Exception line
        if let Some(caps) = pats.python_frame.captures(line) {
            if let Ok(ln) = caps[2].parse::<u32>() {
                self.pending_python_frames
                    .push((caps[1].trim().to_string(), ln, line.to_string()));
                if self.pending_python_frames.len() > 16 {
                    self.pending_python_frames.remove(0);
                }
            }
            return out;
        }
        if !self.pending_python_frames.is_empty() {
            if let Some(caps) = pats.python_exc.captures(line.trim()) {
                let exc_type = caps[1].trim();
                let exc_detail = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
                let msg = if exc_detail.is_empty() {
                    exc_type.to_string()
                } else {
                    format!("{exc_type}: {exc_detail}")
                };
                let frames = std::mem::take(&mut self.pending_python_frames);
                let (fp, ln) = frames
                    .last()
                    .map(|(f, l, _)| (Some(f.clone()), Some(*l)))
                    .unwrap_or((None, None));
                let mut snippet_lines: Vec<String> = frames
                    .iter()
                    .rev()
                    .take(4)
                    .rev()
                    .map(|(_, _, raw)| raw.clone())
                    .collect();
                snippet_lines.push(line.to_string());
                out.push(ParsedDiagnostic {
                    severity: if exc_type.ends_with("Warning") {
                        DiagnosticSeverity::Warning
                    } else {
                        DiagnosticSeverity::Error
                    },
                    file_path: fp,
                    line: ln,
                    col: None,
                    message: msg,
                    raw_snippet: snippet_lines.join("\n"),
                });
                return out;
            }
        }

        // 6. TypeScript compiler errors
        if let Some(caps) = pats
            .ts_paren
            .captures(line)
            .or_else(|| pats.ts_colon.captures(line))
        {
            let sev = if caps[4].eq_ignore_ascii_case("warning") {
                DiagnosticSeverity::Warning
            } else {
                DiagnosticSeverity::Error
            };
            out.push(ParsedDiagnostic {
                severity: sev,
                file_path: Some(caps[1].trim().to_string()),
                line: caps[2].parse().ok(),
                col: caps[3].parse().ok(),
                message: caps[5].trim().to_string(),
                raw_snippet: line.to_string(),
            });
            return out;
        }

        // 7. Rust short single-line format
        if let Some(caps) = pats.rust_short.captures(line) {
            let sev = if caps[4].eq_ignore_ascii_case("warning") {
                DiagnosticSeverity::Warning
            } else {
                DiagnosticSeverity::Error
            };
            out.push(ParsedDiagnostic {
                severity: sev,
                file_path: Some(caps[1].trim().to_string()),
                line: caps[2].parse().ok(),
                col: caps[3].parse().ok(),
                message: caps[5].trim().to_string(),
                raw_snippet: line.to_string(),
            });
            return out;
        }

        // 8. Rust multi-line header (`error[E0308]: ...` / `warning: ...`)
        if let Some(caps) = pats.rust_header.captures(line.trim()) {
            let kind = &caps[1];
            let detail = caps[2].trim();
            if !is_rust_summary_noise(detail) {
                let sev = if kind.starts_with("warning") {
                    DiagnosticSeverity::Warning
                } else {
                    DiagnosticSeverity::Error
                };
                let full_msg = if kind.contains('[') {
                    format!("{kind}: {detail}")
                } else {
                    detail.to_string()
                };
                self.pending_rust = Some((sev, full_msg, vec![line.to_string()], 0));
            }
            return out;
        }

        // 9. C / C++ / GCC / Clang
        if let Some(caps) = pats.gcc_clang.captures(line) {
            let sev = if caps[4].eq_ignore_ascii_case("warning") {
                DiagnosticSeverity::Warning
            } else {
                DiagnosticSeverity::Error
            };
            out.push(ParsedDiagnostic {
                severity: sev,
                file_path: Some(caps[1].trim().to_string()),
                line: caps[2].parse().ok(),
                col: caps.get(3).and_then(|m| m.as_str().parse().ok()),
                message: caps[5].trim().to_string(),
                raw_snippet: line.to_string(),
            });
            return out;
        }

        // 10. Java javac compile error
        if let Some(caps) = pats.java_javac.captures(line) {
            let sev = if caps[3].eq_ignore_ascii_case("warning") {
                DiagnosticSeverity::Warning
            } else {
                DiagnosticSeverity::Error
            };
            out.push(ParsedDiagnostic {
                severity: sev,
                file_path: Some(caps[1].trim().to_string()),
                line: caps[2].parse().ok(),
                col: None,
                message: caps[4].trim().to_string(),
                raw_snippet: line.to_string(),
            });
            return out;
        }

        // 11. Go panic header
        if let Some(caps) = pats.go_panic.captures(line.trim()) {
            self.pending_go_panic = Some((caps[1].trim().to_string(), vec![line.to_string()], 0));
            return out;
        }

        // 12. Go compiler error (`main.go:14:2: undefined: foo`)
        if let Some(caps) = pats.go_compile.captures(line.trim()) {
            let msg = caps[4].trim();
            if !msg.starts_with("+0x") && !msg.is_empty() {
                out.push(ParsedDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    file_path: Some(caps[1].trim().to_string()),
                    line: caps[2].parse().ok(),
                    col: caps.get(3).and_then(|m| m.as_str().parse().ok()),
                    message: msg.to_string(),
                    raw_snippet: line.to_string(),
                });
                return out;
            }
        }

        // 13. Java runtime exception header
        if let Some(caps) = pats.java_exc.captures(line.trim()) {
            let cls = caps[1].trim();
            if cls.contains('.') || line.trim().starts_with("Exception in thread") {
                let detail = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
                let msg = if detail.is_empty() {
                    cls.to_string()
                } else {
                    format!("{cls}: {detail}")
                };
                self.pending_java = Some((msg, vec![line.to_string()], 0));
                return out;
            }
        }

        // 14. ESLint stylish format (file path header + indented `line:col error msg rule`)
        if let Some(caps) = pats.eslint_file_header.captures(line.trim()) {
            self.pending_eslint_file = Some(caps[1].trim().to_string());
            return out;
        }
        if let Some(ref cur_file) = self.pending_eslint_file {
            if let Some(caps) = pats.eslint_line.captures(line) {
                let sev = if caps[3].eq_ignore_ascii_case("warning") {
                    DiagnosticSeverity::Warning
                } else {
                    DiagnosticSeverity::Error
                };
                let rule = caps.get(5).map(|m| m.as_str()).unwrap_or("");
                let msg = if rule.is_empty() {
                    caps[4].trim().to_string()
                } else {
                    format!("{} ({rule})", caps[4].trim())
                };
                out.push(ParsedDiagnostic {
                    severity: sev,
                    file_path: Some(cur_file.clone()),
                    line: caps[1].parse().ok(),
                    col: caps[2].parse().ok(),
                    message: msg,
                    raw_snippet: format!("{cur_file}\n{line}"),
                });
                return out;
            }
        }

        // 15. Vite / esbuild / JS runtime error header
        if let Some(caps) = pats.vite_esbuild_err.captures(line.trim()) {
            self.pending_esbuild = Some((caps[1].trim().to_string(), vec![line.to_string()], 0));
            return out;
        }
        if let Some(caps) = pats.js_runtime_err.captures(line.trim()) {
            let msg = format!("{}: {}", caps[1].trim(), caps[2].trim());
            self.pending_esbuild = Some((msg, vec![line.to_string()], 0));
            return out;
        }

        out
    }
}

/// Pure function helper for parsing a multi-line text block deterministically.
pub fn parse_diagnostics_block(text: &str) -> Vec<ParsedDiagnostic> {
    let mut state = StreamParseState::default();
    let mut results = Vec::new();
    for line in text.lines() {
        results.extend(state.feed_line(line));
    }
    results
}

fn normalize_message(msg: &str) -> String {
    msg.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn compute_fingerprint(
    project_id: Option<&str>,
    source: &str,
    file_path: Option<&str>,
    line: Option<u32>,
    normalized_message: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(project_id.unwrap_or("").as_bytes());
    hasher.update(b"|");
    hasher.update(source.as_bytes());
    hasher.update(b"|");
    hasher.update(file_path.unwrap_or("").as_bytes());
    hasher.update(b"|");
    hasher.update(line.unwrap_or(0).to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(normalized_message.as_bytes());
    let digest = hasher.finalize();
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub struct DiagnosticsStore {
    events: EventBus,
    items: Mutex<Vec<DiagnosticItem>>,
    streams: Mutex<HashMap<String, StreamParseState>>,
}

impl DiagnosticsStore {
    pub fn new(events: EventBus) -> Self {
        Self {
            events,
            items: Mutex::new(Vec::new()),
            streams: Mutex::new(HashMap::new()),
        }
    }

    pub fn ingest_text(
        &self,
        project_id: Option<&str>,
        source: &str,
        service_id: Option<&str>,
        text: &str,
    ) -> usize {
        let mut added = 0usize;
        for line in text.lines() {
            added += self.ingest_line_internal(project_id, source, service_id, line, false);
        }
        if added > 0 {
            self.emit_summary(project_id);
        }
        added
    }

    pub fn ingest_line(
        &self,
        project_id: Option<&str>,
        source: &str,
        service_id: Option<&str>,
        line: &str,
    ) -> usize {
        self.ingest_line_internal(project_id, source, service_id, line, true)
    }

    fn ingest_line_internal(
        &self,
        project_id: Option<&str>,
        source: &str,
        service_id: Option<&str>,
        line: &str,
        emit_immediately: bool,
    ) -> usize {
        let stream_key = format!(
            "{}:{}:{}",
            project_id.unwrap_or(""),
            source,
            service_id.unwrap_or("")
        );
        let parsed = {
            let Ok(mut streams) = self.streams.lock() else {
                return 0;
            };
            if streams.len() > 128 && !streams.contains_key(&stream_key) {
                streams.clear();
            }
            let st = streams.entry(stream_key).or_default();
            st.feed_line(line)
        };

        if parsed.is_empty() {
            return 0;
        }

        let count = parsed.len();
        for p in parsed {
            self.upsert(project_id, source, service_id, p);
        }
        if emit_immediately {
            self.emit_summary(project_id);
        }
        count
    }

    pub fn record_nonzero_exit(
        &self,
        project_id: Option<&str>,
        source: &str,
        service_id: Option<&str>,
        title: &str,
        exit_code: Option<i32>,
        output_tail: &str,
    ) {
        let clean_tail = strip_ansi(output_tail);
        let snippet_lines: Vec<&str> = clean_tail
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        let last_five: String = snippet_lines
            .iter()
            .rev()
            .take(5)
            .rev()
            .copied()
            .collect::<Vec<_>>()
            .join("\n");

        let code_str = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unknown".into());
        let msg = format!("{title} 异常退出 (exit {code_str})");
        self.upsert(
            project_id,
            source,
            service_id,
            ParsedDiagnostic {
                severity: DiagnosticSeverity::Error,
                file_path: None,
                line: None,
                col: None,
                message: msg,
                raw_snippet: if last_five.is_empty() {
                    format!("exit code: {code_str}")
                } else {
                    last_five
                },
            },
        );
        self.emit_summary(project_id);
    }

    fn upsert(
        &self,
        project_id: Option<&str>,
        source: &str,
        service_id: Option<&str>,
        parsed: ParsedDiagnostic,
    ) {
        let normalized_msg = normalize_message(&parsed.message);
        if normalized_msg.is_empty() {
            return;
        }
        let fp = compute_fingerprint(
            project_id,
            source,
            parsed.file_path.as_deref(),
            parsed.line,
            &normalized_msg,
        );
        let now = Utc::now().to_rfc3339();

        let Ok(mut items) = self.items.lock() else {
            return;
        };
        if let Some(existing) = items.iter_mut().find(|d| d.fingerprint == fp) {
            existing.count = existing.count.saturating_add(1);
            existing.last_seen = now;
            if parsed.raw_snippet.len() > existing.raw_snippet.len() {
                existing.raw_snippet = parsed.raw_snippet;
            }
            if existing.service_id.is_none() && service_id.is_some() {
                existing.service_id = service_id.map(ToOwned::to_owned);
            }
            return;
        }

        let item = DiagnosticItem {
            id: format!("diag_{}", Uuid::new_v4().simple()),
            fingerprint: fp,
            project_id: project_id.map(ToOwned::to_owned),
            source: source.to_string(),
            service_id: service_id.map(ToOwned::to_owned),
            severity: parsed.severity,
            file_path: parsed.file_path,
            line: parsed.line,
            col: parsed.col,
            message: normalized_msg,
            raw_snippet: parsed.raw_snippet,
            count: 1,
            first_seen: now.clone(),
            last_seen: now,
        };
        items.push(item);

        if items.len() > MAX_DIAGNOSTICS {
            // Evict oldest by last_seen
            items.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
            items.truncate(MAX_DIAGNOSTICS);
        }
    }

    pub fn list(
        &self,
        project_id: Option<&str>,
        source: Option<&str>,
        severity: Option<DiagnosticSeverity>,
        limit: usize,
    ) -> Vec<DiagnosticItem> {
        let Ok(items) = self.items.lock() else {
            return Vec::new();
        };
        let mut filtered: Vec<DiagnosticItem> = items
            .iter()
            .filter(|d| {
                if let Some(pid) = project_id {
                    if d.project_id.as_deref() != Some(pid) {
                        return false;
                    }
                }
                if let Some(src) = source {
                    if !src.is_empty() && !d.source.eq_ignore_ascii_case(src) {
                        return false;
                    }
                }
                if let Some(sev) = severity {
                    if d.severity != sev {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        filtered.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        let cap = if limit == 0 { 100 } else { limit.min(MAX_DIAGNOSTICS) };
        filtered.truncate(cap);
        filtered
    }

    pub fn summary(&self, project_id: Option<&str>) -> DiagnosticsSummary {
        let Ok(items) = self.items.lock() else {
            return DiagnosticsSummary {
                error_count: 0,
                warning_count: 0,
                total: 0,
            };
        };
        let mut error_count = 0usize;
        let mut warning_count = 0usize;
        for d in items.iter() {
            if let Some(pid) = project_id {
                if d.project_id.as_deref() != Some(pid) {
                    continue;
                }
            }
            match d.severity {
                DiagnosticSeverity::Error => error_count += 1,
                DiagnosticSeverity::Warning => warning_count += 1,
            }
        }
        DiagnosticsSummary {
            error_count,
            warning_count,
            total: error_count + warning_count,
        }
    }

    pub fn clear(&self, project_id: Option<&str>) {
        if let Ok(mut items) = self.items.lock() {
            if let Some(pid) = project_id {
                items.retain(|d| d.project_id.as_deref() != Some(pid));
            } else {
                items.clear();
            }
        }
        if let Ok(mut streams) = self.streams.lock() {
            if let Some(pid) = project_id {
                let prefix = format!("{pid}:");
                streams.retain(|k, _| !k.starts_with(&prefix));
            } else {
                streams.clear();
            }
        }
        self.emit_summary(project_id);
    }

    fn emit_summary(&self, project_id: Option<&str>) {
        let sum = self.summary(project_id);
        self.events.emit(KernelEvent::DiagnosticsUpdated {
            project_id: project_id.map(ToOwned::to_owned),
            error_count: sum.error_count,
            warning_count: sum.warning_count,
            total: sum.total,
        });
    }
}
