use kova_kernel::{
    enforce_json_byte_budget, BUDGET_DIAGNOSTICS_ERRORS, BUDGET_DOC_CONVERT, BUDGET_DOC_DIFF,
    BUDGET_FILE_PREVIEW, BUDGET_GIT_CONTEXT, BUDGET_HARDWARE_SERIAL, BUDGET_SERVICE_MANAGE,
    BUDGET_TERMINAL_SNAPSHOT, BUDGET_WORKSPACE_OVERVIEW,
};
use serde_json::{json, Value};

use crate::client::KovaMcpClient;

/// Returns the MCP `tools/list` schema array for all 9 Kova token-efficient tools.
pub fn list_tools_schema() -> Vec<Value> {
    vec![
        json!({
            "name": "kova_workspace_overview",
            "description": "High-density project & companion workbench snapshot (<= 8 KiB): returns project DNA, top-level files, Git branch/changes summary, managed service health, active error counts, PTY terminal count, and serial port status in a single call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Optional absolute path to a project directory. Defaults to the active/most-recent Kova project."
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_diagnostics_errors",
            "description": "Returns fingerprint-deduplicated structured compiler/runtime errors and warnings with file, line, column, count, and up to 5 lines of clean ANSI-stripped stack snippet (<= 16 KiB) instead of noisy build logs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Optional project directory path to scope diagnostics."
                    },
                    "source": {
                        "type": "string",
                        "description": "Optional source filter: 'service', 'task', or 'terminal'."
                    },
                    "severity": {
                        "type": "string",
                        "enum": ["error", "warning", "all"],
                        "description": "Severity filter (default: 'all')."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "Maximum deduplicated items to return (default: 30)."
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_file_preview",
            "description": "Read-only paginated preview (<= 24 KiB) for source code, JSON/YAML/TOML/CSV, Markdown, DOCX/XLSX/PPTX/PDF/RTF, firmware ELF, STM32 .ioc, SQLite, and archives. Extracts office/binary documents into clean Markdown/tables with nextStartLine cursor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute file path or relative path within project_path."
                    },
                    "project_path": {
                        "type": "string",
                        "description": "Optional project root directory when path is relative (enforces traversal protection)."
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based starting line for pagination (default: 1)."
                    },
                    "max_lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 2000,
                        "description": "Maximum lines to return (default: 200)."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["auto", "text", "structured"],
                        "description": "Extraction presentation mode (default: 'auto')."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_git_context",
            "description": "Compact read-only Git context (<= 24 KiB): 'summary' returns branch, HEAD, recent commits, and +n/-n file stats; 'diff' returns targeted working-tree/ref diff; 'commit' returns commit metadata, file stats, and optional single-file diff.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Absolute path to the Git repository directory."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["summary", "diff", "commit"],
                        "description": "Query mode: 'summary', 'diff', or 'commit'."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional Git revision/branch/commit hash (for 'diff' or 'commit')."
                    },
                    "file_path": {
                        "type": "string",
                        "description": "Optional repo-relative file path to narrow diff output."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Number of recent commits in 'summary' mode (default: 15)."
                    }
                },
                "required": ["project_path", "mode"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_doc_diff",
            "description": "Zero-working-tree-pollution document & structured diff across Git revisions (<= 24 KiB). Supports DOCX, XLSX, PPTX, PDF, RTF, Markdown, JSON, YAML, TOML, CSV, and code without ever running git checkout.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Absolute path to the Git repository directory."
                    },
                    "file_path": {
                        "type": "string",
                        "description": "Repository-relative path to the file."
                    },
                    "base_rev": {
                        "type": "string",
                        "description": "Base Git revision (default: 'HEAD'; also supports '__EMPTY__')."
                    },
                    "target_rev": {
                        "type": "string",
                        "description": "Target Git revision (default: '__WORKING__' for current working tree)."
                    }
                },
                "required": ["project_path", "file_path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_doc_convert",
            "description": "Converts documents or transpiles structured data (JSON/YAML/TOML/CSV/SQL/OpenAPI -> Markdown/DOCX/HTML or OS-supported document formats) with atomic write and overwrite protection (<= 8 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": {
                        "type": "string",
                        "description": "Absolute path to the source file."
                    },
                    "output_path": {
                        "type": "string",
                        "description": "Explicit target output file path."
                    },
                    "target_format": {
                        "type": "string",
                        "description": "Target format (e.g. 'md', 'markdown', 'docx', 'html', 'pdf', 'json', 'yaml', 'toml', 'csv')."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Must be explicitly true to overwrite an existing output_path (default: false)."
                    }
                },
                "required": ["input_path", "output_path", "target_format"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_service_manage",
            "description": "Discovers, observes, orchestrates, and tails ANSI-stripped logs for project frontend/backend/database/Docker services (<= 16 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Absolute path to the project directory."
                    },
                    "action": {
                        "type": "string",
                        "enum": ["list", "start", "stop", "restart", "logs"],
                        "description": "Action to perform on project services."
                    },
                    "service_id": {
                        "type": "string",
                        "description": "Service ID (required for 'start', 'stop', 'restart', 'logs')."
                    },
                    "tail_lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Number of recent log lines to return when action='logs' (default: 80)."
                    }
                },
                "required": ["project_path", "action"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_terminal_snapshot",
            "description": "Lists active built-in Kova PTY terminal sessions or reads the last N lines of ANSI-stripped clean output from a session (<= 16 KiB). Requires Kova Desktop running to share live terminals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Optional terminal session ID. Omit to list active terminal sessions."
                    },
                    "tail_lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 1000,
                        "description": "Number of clean tail lines to read when session_id is provided (default: 120)."
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "kova_hardware_serial",
            "description": "OS-aware hardware & serial companion tool (<= 16 KiB): lists serial ports and installed embedded toolchains, reads ANSI-stripped serial monitor tail, or performs exclusive-lease firmware flashing with boot log capture (requires confirm: true and whitelisted flasher).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_ports", "list_toolchains", "read_tail", "flash_capture"],
                        "description": "Hardware operation to perform."
                    },
                    "port": {
                        "type": "string",
                        "description": "Serial port name (e.g. '/dev/cu.usbserial-*', '/dev/ttyUSB0', 'COM3')."
                    },
                    "tail_lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Number of serial lines to read for 'read_tail' (default: 100)."
                    },
                    "flash_command": {
                        "type": "string",
                        "description": "Whitelisted flasher tool name for 'flash_capture' (e.g. 'pio', 'esptool', 'probe-rs', 'st-flash', 'openocd', 'idf.py', 'avrdude', 'wchisp', 'arduino-cli', or 'auto')."
                    },
                    "flash_args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Argument vector passed to the whitelisted flasher tool."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Optional working directory for 'flash_capture' (e.g. PlatformIO / ESP-IDF project root)."
                    },
                    "firmware_path": {
                        "type": "string",
                        "description": "Optional firmware artifact path (.bin / .hex / .elf) for 'flash_capture'."
                    },
                    "chip": {
                        "type": "string",
                        "description": "Optional target MCU/chip identifier (e.g. 'esp32', 'STM32F407VGTx')."
                    },
                    "baud_rate": {
                        "type": "integer",
                        "minimum": 300,
                        "maximum": 4000000,
                        "description": "Optional baud rate used for flashing or post-flash serial capture."
                    },
                    "flash_offset": {
                        "type": "string",
                        "description": "Optional flash base address offset (e.g. '0x0', '0x08000000')."
                    },
                    "capture_after_ms": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 10000,
                        "description": "Milliseconds to capture serial boot output after flashing (default: 2000)."
                    },
                    "confirm": {
                        "type": "boolean",
                        "description": "Required explicit confirmation (must be true) for 'flash_capture'."
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }),
    ]
}

/// Maps MCP tool name to `(ipc_method, byte_budget)`.
pub fn resolve_tool(name: &str) -> Option<(&'static str, usize)> {
    match name {
        "kova_workspace_overview" => Some(("workspace_overview", BUDGET_WORKSPACE_OVERVIEW)),
        "kova_diagnostics_errors" => Some(("diagnostics_errors", BUDGET_DIAGNOSTICS_ERRORS)),
        "kova_file_preview" => Some(("file_preview", BUDGET_FILE_PREVIEW)),
        "kova_git_context" => Some(("git_context", BUDGET_GIT_CONTEXT)),
        "kova_doc_diff" => Some(("doc_diff", BUDGET_DOC_DIFF)),
        "kova_doc_convert" => Some(("doc_convert", BUDGET_DOC_CONVERT)),
        "kova_service_manage" => Some(("service_manage", BUDGET_SERVICE_MANAGE)),
        "kova_terminal_snapshot" => Some(("terminal_snapshot", BUDGET_TERMINAL_SNAPSHOT)),
        "kova_hardware_serial" => Some(("hardware_serial", BUDGET_HARDWARE_SERIAL)),
        _ => None,
    }
}

/// Invokes a named MCP tool, enforces strict UTF-8 byte budget on the compact JSON output,
/// and returns an MCP `tools/call` response object.
pub fn call_tool(
    client: &mut KovaMcpClient,
    name: &str,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let Some((ipc_method, budget)) = resolve_tool(name) else {
        return Err((-32602, format!("Unknown tool: {name}")));
    };

    if !arguments.is_object() && !arguments.is_null() {
        return Err((-32602, "Tool arguments must be a JSON object".into()));
    }
    let args = if arguments.is_null() {
        json!({})
    } else {
        arguments
    };

    match client.call(ipc_method, args) {
        Ok((result, _mode)) => {
            let bounded = enforce_json_byte_budget(result, budget);
            let compact = serde_json::to_string(&bounded).unwrap_or_else(|_| "{}".into());
            Ok(json!({
                "content": [{ "type": "text", "text": compact }],
                "isError": false
            }))
        }
        Err(err) => {
            let err_payload = enforce_json_byte_budget(
                json!({
                    "ok": false,
                    "tool": name,
                    "error": err.to_string(),
                }),
                budget.min(4096),
            );
            let compact = serde_json::to_string(&err_payload).unwrap_or_else(|_| {
                format!("{{\"ok\":false,\"error\":\"{}\"}}", err)
            });
            Ok(json!({
                "content": [{ "type": "text", "text": compact }],
                "isError": true
            }))
        }
    }
}
