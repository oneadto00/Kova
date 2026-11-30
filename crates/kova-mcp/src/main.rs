use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use kova_ipc::{default_kova_home, IpcClient, IpcEndpoint, IpcError, SpawnConfig};
use kova_protocol::mcp::{
    strip_ansi, truncate_utf8_budget, DynamicMcpTool, MCP_BUDGET_ACTION, MCP_BUDGET_DIAGNOSTICS,
    MCP_BUDGET_INSPECT, MCP_BUDGET_OVERVIEW, MCP_BUDGET_RUNTIME, MCP_BUDGET_TERMINAL,
};
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcErrorCode};
use kova_protocol::KOVA_VERSION;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ConfigTarget {
    ClaudeCode,
    Codex,
    Cursor,
    Antigravity,
    Generic,
}

#[derive(Debug, Parser)]
#[command(
    name = "kova-mcp",
    version = KOVA_VERSION,
    about = "Kova v2 thin dynamic stdio MCP adapter (logs strictly to stderr)"
)]
struct Args {
    /// Print ready-to-paste client MCP configuration and exit.
    #[arg(long, value_enum)]
    print_config: Option<ConfigTarget>,

    /// Override KOVA_HOME directory.
    #[arg(long)]
    home: Option<PathBuf>,

    /// Override daemon IPC socket/pipe endpoint.
    #[arg(long)]
    socket: Option<String>,

    /// Explicit path to `kovad` binary for auto-spawn.
    #[arg(long)]
    daemon_bin: Option<PathBuf>,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();

    if let Some(target) = args.print_config {
        print_client_config(target);
        return;
    }

    if let Err(err) = run_stdio_loop(args).await {
        eprintln!("kova-mcp fatal error: {err}");
        std::process::exit(1);
    }
}

fn print_client_config(target: ConfigTarget) {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "kova-mcp".to_string());

    let cfg = match target {
        ConfigTarget::ClaudeCode => json!({
            "mcpServers": {
                "kova": {
                    "type": "stdio",
                    "command": exe,
                    "args": []
                }
            }
        }),
        ConfigTarget::Codex => json!({
            "mcp_servers": {
                "kova": {
                    "command": exe,
                    "args": []
                }
            }
        }),
        ConfigTarget::Cursor | ConfigTarget::Antigravity | ConfigTarget::Generic => json!({
            "mcpServers": {
                "kova": {
                    "command": exe,
                    "args": []
                }
            }
        }),
    };

    println!(
        "{}",
        serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".into())
    );
}

async fn run_stdio_loop(args: Args) -> Result<(), String> {
    let kova_home = args.home.clone().unwrap_or_else(default_kova_home);
    let endpoint = match &args.socket {
        Some(raw) => IpcEndpoint::from_override(raw),
        None => IpcEndpoint::default_for_home(&kova_home),
    };
    let spawn_cfg = SpawnConfig {
        kova_home,
        endpoint,
        daemon_bin: args.daemon_bin,
        startup_timeout: Duration::from_secs(10),
    };

    let mut client: Option<IpcClient> = None;
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| format!("stdin read error: {e}"))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                eprintln!("kova-mcp invalid JSON-RPC input: {err}");
                write_stdout_frame(&json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {err}") }
                }))?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications have no `id` and expect no reply.
        if id.is_none() || method == "notifications/initialized" {
            continue;
        }
        let req_id = id.unwrap();

        let response = match method {
            "initialize" => {
                let negotiated = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": {
                                "listChanged": true
                            }
                        },
                        "serverInfo": {
                            "name": "kova-mcp",
                            "version": KOVA_VERSION
                        }
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => {
                let ipc = ensure_connected(&mut client, &spawn_cfg).await;
                let mut tools = core_mcp_tools();
                match ipc {
                    Ok(c) => match c.call(methods::MCP_TOOLS_LIST, json!({})).await {
                        Ok(val) => {
                            if let Some(dyn_tools) = val.get("tools").and_then(|v| {
                                serde_json::from_value::<Vec<DynamicMcpTool>>(v.clone()).ok()
                            }) {
                                for dt in dyn_tools {
                                    tools.push(json!({
                                        "name": dt.name,
                                        "description": format!("[{}] {}", dt.module_id, dt.description),
                                        "inputSchema": dt.input_schema,
                                    }));
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("kova-mcp failed fetching dynamic tools: {err}");
                        }
                    },
                    Err(err) => {
                        eprintln!("kova-mcp failed connecting to kovad for tools/list: {err}");
                    }
                }
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "tools": tools
                    }
                })
            }
            "tools/call" => {
                let tool_name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                match ensure_connected(&mut client, &spawn_cfg).await {
                    Ok(c) => {
                        let call_res = dispatch_mcp_tool_call(c, tool_name, arguments).await;
                        match call_res {
                            Ok((text, is_error)) => json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "result": {
                                    "content": [{
                                        "type": "text",
                                        "text": text
                                    }],
                                    "isError": is_error
                                }
                            }),
                            Err(err) => {
                                eprintln!("kova-mcp tool `{tool_name}` error: {err}");
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": {
                                        "content": [{
                                            "type": "text",
                                            "text": format_ipc_error_text(&err)
                                        }],
                                        "isError": true
                                    }
                                })
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("kova-mcp daemon connection error: {err}");
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": {
                                "code": -32000,
                                "message": format!("failed connecting to kovad: {err}")
                            }
                        })
                    }
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {other}")
                }
            }),
        };

        write_stdout_frame(&response)?;
    }

    Ok(())
}

async fn ensure_connected<'a>(
    slot: &'a mut Option<IpcClient>,
    cfg: &SpawnConfig,
) -> Result<&'a IpcClient, IpcError> {
    if slot.is_none() {
        let conn = IpcClient::connect_or_spawn(ClientKind::McpAgent, cfg.clone()).await?;
        *slot = Some(conn);
    }
    Ok(slot.as_ref().unwrap())
}

async fn dispatch_mcp_tool_call(
    client: &IpcClient,
    tool_name: &str,
    arguments: Value,
) -> Result<(String, bool), IpcError> {
    let (rpc_method, rpc_params, budget) = match tool_name {
        "kova_overview" => (methods::MCP_OVERVIEW, arguments, MCP_BUDGET_OVERVIEW),
        "kova_diagnostics" => (methods::MCP_DIAGNOSTICS, arguments, MCP_BUDGET_DIAGNOSTICS),
        "kova_runtime" => (methods::MCP_RUNTIME, arguments, MCP_BUDGET_RUNTIME),
        "kova_terminal" => (methods::MCP_TERMINAL, arguments, MCP_BUDGET_TERMINAL),
        "kova_inspect" => (methods::MCP_INSPECT, arguments, MCP_BUDGET_INSPECT),
        "kova_action" => (methods::MCP_ACTION, arguments, MCP_BUDGET_ACTION),
        dynamic => (
            methods::MCP_TOOLS_CALL,
            json!({
                "name": dynamic,
                "arguments": arguments,
            }),
            MCP_BUDGET_ACTION,
        ),
    };

    match client.call(rpc_method, rpc_params).await {
        Ok(val) => {
            let max_bytes = val
                .get("maxBytes")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(budget);
            let raw_text = if let Some(s) = val.get("content").and_then(|v| v.as_str()) {
                s.to_string()
            } else {
                serde_json::to_string(&val).unwrap_or_else(|_| "{}".into())
            };
            let clean = strip_ansi(&raw_text);
            let (bounded, _) = truncate_utf8_budget(&clean, max_bytes);
            Ok((bounded, false))
        }
        Err(IpcError::Rpc(rpc_err)) if rpc_err.code == RpcErrorCode::ApprovalRequired => {
            let payload = json!({
                "status": "awaiting_approval",
                "message": rpc_err.message,
                "approval": rpc_err.data,
            });
            let (bounded, _) = truncate_utf8_budget(&payload.to_string(), budget);
            Ok((bounded, false))
        }
        Err(err) => Err(err),
    }
}

fn format_ipc_error_text(err: &IpcError) -> String {
    let clean = strip_ansi(&err.to_string());
    let (bounded, _) = truncate_utf8_budget(&clean, 4096);
    bounded
}

/// Strictly writes a single compact JSON-RPC 2.0 NDJSON line to `stdout`.
/// Nothing else in `kova-mcp` is ever allowed to write to `stdout`.
fn write_stdout_frame(val: &Value) -> Result<(), String> {
    let encoded = serde_json::to_string(val).map_err(|e| format!("JSON encode error: {e}"))?;
    let mut out = std::io::stdout().lock();
    out.write_all(encoded.as_bytes())
        .and_then(|_| out.write_all(b"\n"))
        .and_then(|_| out.flush())
        .map_err(|e| format!("stdout write error: {e}"))
}

/// The 6 stable core system tools defined by Kova v2 architecture.
fn core_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "kova_overview",
            "description": "High-density project/services/connections/diagnostics/checks snapshot (<= 8 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "kova_diagnostics",
            "description": "Deduplicated structured diagnostics with recommended R1/R2/R3 remediation plans (<= 16 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "kova_runtime",
            "description": "Observe services, checks, and ANSI-stripped tail logs (<= 16 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "logs"] },
                    "source": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "kova_terminal",
            "description": "List active daemon-owned PTY sessions or read recent clean OSC 133 command blocks (<= 16 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "kova_inspect",
            "description": "Invoke installed read-only previewers, differs, or ReadOnly query drivers (<= 24 KiB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["preview", "diff", "query"] },
                    "scope": { "type": "object" },
                    "path": { "type": "string" },
                    "mime": { "type": "string" },
                    "ext": { "type": "string" },
                    "left": {},
                    "right": {},
                    "connectionId": { "type": "string" },
                    "statement": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "kova_action",
            "description": "Invoke module tasks or remediations under SafetyGate; high-risk mutations return awaiting_approval and never self-approve.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["task", "remediation"] },
                    "moduleId": { "type": "string" },
                    "taskId": { "type": "string" },
                    "remediationId": { "type": "string" },
                    "input": { "type": "object" },
                    "approvalId": { "type": "string" }
                }
            }
        }),
    ]
}
