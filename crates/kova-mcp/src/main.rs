mod client;
mod config_gen;
mod tools;

use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use client::KovaMcpClient;

const SERVER_NAME: &str = "kova-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

fn main() -> ExitCode {
    // INVARIANT: Redirect panic diagnostics strictly to stderr so stdout is NEVER polluted.
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(io::stderr(), "[kova-mcp panic] {info}");
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("{SERVER_NAME} {SERVER_VERSION}");
                return ExitCode::SUCCESS;
            }
            "--self-check" => {
                return run_self_check();
            }
            "--print-config" => {
                let Some(target) = args.get(1) else {
                    eprintln!("Usage: kova-mcp --print-config <claude|codex|antigravity|cursor|dsh|generic> [--binary <path>] [--full]");
                    return ExitCode::from(2);
                };
                return run_print_config(target, &args[2..]);
            }
            s if s.starts_with("--print-config=") => {
                let target = &s["--print-config=".len()..];
                return run_print_config(target, &args[1..]);
            }
            "serve" | "--stdio" => {}
            unknown => {
                eprintln!("Unknown argument: {unknown}. Run `kova-mcp --help` for usage.");
                return ExitCode::from(2);
            }
        }
    }

    run_stdio_mcp_server()
}

fn print_help() {
    println!(
        "\
{SERVER_NAME} {SERVER_VERSION} — Kova Companion Workbench MCP Server (stdio)

USAGE:
  kova-mcp                                Start standard MCP stdio server (JSON-RPC 2.0)
  kova-mcp --self-check                   Check desktop host IPC status & data directory
  kova-mcp --print-config <client>        Print ready-to-use MCP config snippet
                                          Clients: claude, codex, antigravity, cursor, dsh, generic
                                          Options: --binary <path>  --full
  kova-mcp --version                      Print version
  kova-mcp --help                         Print this help"
    );
}

fn run_self_check() -> ExitCode {
    match KovaMcpClient::new() {
        Ok(mut client) => {
            let report = client.self_check();
            let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
            );
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            println!(
                "{}",
                json!({
                    "ok": false,
                    "mode": "standalone",
                    "hostOnline": false,
                    "error": e.to_string(),
                })
            );
            ExitCode::from(1)
        }
    }
}

fn run_print_config(target: &str, rest: &[String]) -> ExitCode {
    let mut binary_override: Option<&str> = None;
    let mut full_json = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--binary" => {
                if let Some(val) = rest.get(i + 1) {
                    binary_override = Some(val.as_str());
                    i += 2;
                    continue;
                }
            }
            "--full" => {
                full_json = true;
            }
            _ => {}
        }
        i += 1;
    }

    match config_gen::build_client_config(target, binary_override) {
        Ok(cfg) => {
            if full_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".into())
                );
            } else {
                // Pure valid JSON or TOML snippet on stdout so callers/tools can parse directly
                println!("{}", cfg.snippet);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(2)
        }
    }
}

/// Runs the strict MCP stdio JSON-RPC 2.0 loop.
/// INVARIANT: ONLY single-line JSON-RPC 2.0 response frames are ever written to stdout.
fn run_stdio_mcp_server() -> ExitCode {
    let mut client = match KovaMcpClient::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[kova-mcp] failed initializing client: {e}");
            return ExitCode::from(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                let response = handle_mcp_line(&mut client, trimmed);
                if let Some(resp_val) = response {
                    if let Ok(encoded) = serde_json::to_string(&resp_val) {
                        if writer.write_all(encoded.as_bytes()).is_err()
                            || writer.write_all(b"\n").is_err()
                            || writer.flush().is_err()
                        {
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("[kova-mcp] stdin read error: {e}");
                break;
            }
        }
    }

    ExitCode::SUCCESS
}

fn handle_mcp_line(client: &mut KovaMcpClient, raw: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(json_rpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {e}"),
            ));
        }
    };

    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // Ignore responses or malformed notifications without id
        return id.map(|req_id| {
            json_rpc_error(req_id, -32600, "Invalid Request: missing method field")
        });
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications carry no `id` and MUST NOT produce a JSON-RPC response frame.
    let Some(req_id) = id else {
        if method == "notifications/initialized" || method == "notifications/cancelled" {
            return None;
        }
        return None;
    };

    match method {
        "initialize" => {
            let requested_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-11-25");
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested_ver) {
                requested_ver
            } else {
                "2025-11-25"
            };

            Some(json_rpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION
                    },
                    "instructions": "Kova Companion Workbench MCP server. Prefer these 9 high-density, token-bounded tools over raw shell commands or reading binary/office documents directly."
                }),
            ))
        }
        "ping" => Some(json_rpc_ok(req_id, json!({}))),
        "tools/list" => Some(json_rpc_ok(
            req_id,
            json!({
                "tools": tools::list_tools_schema()
            }),
        )),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Some(json_rpc_error(
                    req_id,
                    -32602,
                    "Invalid params: missing tool name",
                ));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match tools::call_tool(client, tool_name, arguments) {
                Ok(res) => Some(json_rpc_ok(req_id, res)),
                Err((code, message)) => Some(json_rpc_error(req_id, code, &message)),
            }
        }
        "resources/list" => Some(json_rpc_ok(req_id, json!({ "resources": [] }))),
        "prompts/list" => Some(json_rpc_ok(req_id, json!({ "prompts": [] }))),
        other => Some(json_rpc_error(
            req_id,
            -32601,
            &format!("Method not found: {other}"),
        )),
    }
}

fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn json_rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
