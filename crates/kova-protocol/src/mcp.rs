use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::security::RiskLevel;

/// Default UTF-8 byte budgets for the 6 core MCP tools.
pub const MCP_BUDGET_OVERVIEW: usize = 8 * 1024;
pub const MCP_BUDGET_DIAGNOSTICS: usize = 16 * 1024;
pub const MCP_BUDGET_RUNTIME: usize = 16 * 1024;
pub const MCP_BUDGET_TERMINAL: usize = 16 * 1024;
pub const MCP_BUDGET_INSPECT: usize = 24 * 1024;
pub const MCP_BUDGET_ACTION: usize = 16 * 1024;

/// Dynamic MCP tool descriptor exposed by an active Kova module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicMcpTool {
    /// Namespaced tool name, e.g. `kova_mod_<module_id>__<tool_name>` or `<module_id>.<tool_name>`.
    pub name: String,
    pub module_id: String,
    pub description: String,
    pub risk: RiskLevel,
    pub input_schema: Value,
    pub max_output_bytes: usize,
}

/// Strips ANSI CSI, OSC, DCS/APC/PM, and two-byte ESC terminal control sequences from text.
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1B {
            if i + 1 >= bytes.len() {
                break;
            }
            match bytes[i + 1] {
                // CSI: ESC [ ... final byte 0x40..=0x7E
                b'[' => {
                    i += 2;
                    while i < bytes.len() {
                        let b = bytes[i];
                        i += 1;
                        if (0x40..=0x7E).contains(&b) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... terminated by BEL (0x07) or ST (ESC \)
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // DCS / SOS / PM / APC: ESC P / X / ^ / _ ... ST
                b'P' | b'X' | b'^' | b'_' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // Character set designations: ESC ( X, ESC ) X, etc.
                b'(' | b')' | b'*' | b'+' => {
                    i = (i + 3).min(bytes.len());
                }
                // Standard two-byte escape sequence
                _ => {
                    i += 2;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// Strictly truncates `input` so the returned UTF-8 string's byte length is `<= max_bytes`.
/// Never splits a multi-byte UTF-8 character. When truncation occurs, appends a concise
/// truncation marker while still honoring `max_bytes`.
pub fn truncate_utf8_budget(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_string(), false);
    }

    if max_bytes == 0 {
        return (String::new(), true);
    }

    let suffix = format!("\n...[truncated; original={} bytes]", input.len());
    if max_bytes <= suffix.len() {
        let cut = floor_char_boundary(input, max_bytes);
        return (input[..cut].to_string(), true);
    }

    let content_budget = max_bytes - suffix.len();
    let cut = floor_char_boundary(input, content_budget);
    let mut out = String::with_capacity(cut + suffix.len());
    out.push_str(&input[..cut]);
    out.push_str(&suffix);
    (out, true)
}

/// Serializes a JSON value cleanly and enforces a strict UTF-8 byte budget.
pub fn truncate_json_value_budget(value: &Value, max_bytes: usize) -> (String, bool) {
    let serialized = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    truncate_utf8_budget(&serialized, max_bytes)
}

/// Pure helper finding the largest UTF-8 character boundary `<= max_bytes`.
pub fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}
