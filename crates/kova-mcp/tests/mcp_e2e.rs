use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use kova_ipc::{IpcClient, IpcEndpoint, SpawnConfig};
use kova_protocol::methods;
use kova_protocol::rpc::ClientKind;
use serde_json::{json, Value};

fn find_kovad_bin() -> PathBuf {
    let mcp_bin = PathBuf::from(env!("CARGO_BIN_EXE_kova-mcp"));
    let dir = mcp_bin.parent().unwrap();
    let name = if cfg!(windows) { "kovad.exe" } else { "kovad" };
    dir.join(name)
}

fn write_l3_mcp_fixture(modules_dir: &Path, secret_value: &str) {
    let mod_dir = modules_dir.join("l3-mcp-fixture");
    std::fs::create_dir_all(&mod_dir).unwrap();

    let manifest = r#"
id = "l3-mcp-fixture"
name = "L3 MCP Fixture"
version = "0.1.0"
description = "Exposes dynamic MCP tool with ANSI, secrets, and large UTF-8 output"
runtime = "l3Sidecar"
capabilities = ["mcpExpose"]

[runtimeConfig]
entry = "python3"
args = ["-u", "sidecar.py"]
idleTtlSecs = 60

[[contributions.mcpTools]]
name = "budget_secret_tool"
description = "Emits ANSI, secret, and large UTF-8 text to test MCP stripping/redaction/budget"
risk = "read"
handler = "mcp.budget"
maxOutputBytes = 256
"#;

    let py = format!(
        r#"import json, sys

print("sidecar stderr log must never touch mcp stdout", file=sys.stderr, flush=True)

def respond(req_id, result):
    sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": req_id, "result": result}}) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    req_id = req.get("id")
    method = req.get("method")
    if method == "initialize":
        respond(req_id, {{"moduleId": "l3-mcp-fixture", "version": "0.1.0", "methods": ["invoke", "shutdown"]}})
    elif method == "shutdown":
        respond(req_id, {{"ok": True}})
        break
    elif method == "invoke":
        payload = "\x1b[31mANSI_COLOR\x1b[0m secret={secret} " + ("你好世界🚀" * 100)
        respond(req_id, {{"message": payload}})
"#,
        secret = secret_value
    );

    std::fs::write(mod_dir.join("module.toml"), manifest).unwrap();
    std::fs::write(mod_dir.join("sidecar.py"), py).unwrap();
}

#[tokio::test]
async fn mcp_stdio_end_to_end_dynamic_tools_zero_stdout_noise_redaction_and_utf8_budget() {
    let kovad = find_kovad_bin();
    assert!(
        kovad.is_file(),
        "kovad binary must exist at {}",
        kovad.display()
    );

    // 1. Verify `--print-config` outputs valid JSON config.
    let cfg_out = Command::new(env!("CARGO_BIN_EXE_kova-mcp"))
        .args(["--print-config", "claude-code"])
        .output()
        .unwrap();
    assert!(cfg_out.status.success());
    let cfg_json: Value = serde_json::from_slice(&cfg_out.stdout).unwrap();
    assert!(cfg_json["mcpServers"]["kova"]["command"].is_string());

    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let modules_dir = kova_home.join("modules");
    let secret_plaintext = "MCP_TOP_SECRET_TOKEN_554433";
    write_l3_mcp_fixture(&modules_dir, secret_plaintext);

    // Pre-seed Vault secret via trusted CLI connection to kovad.
    let endpoint = IpcEndpoint::default_for_home(&kova_home);
    std::env::set_var("KOVA_VAULT_BACKEND", "file");
    let cli = IpcClient::connect_or_spawn(
        ClientKind::CliInteractive,
        SpawnConfig {
            kova_home: kova_home.clone(),
            endpoint: endpoint.clone(),
            daemon_bin: Some(kovad.clone()),
            startup_timeout: Duration::from_secs(10),
        },
    )
    .await
    .unwrap();
    cli.call(
        methods::SECRET_SET,
        json!({ "key": "mcp_secret", "value": secret_plaintext }),
    )
    .await
    .unwrap();

    // 2. Spawn `kova-mcp` stdio process.
    let mut mcp_proc = Command::new(env!("CARGO_BIN_EXE_kova-mcp"))
        .env("KOVA_VAULT_BACKEND", "file")
        .arg("--home")
        .arg(&kova_home)
        .arg("--daemon-bin")
        .arg(&kovad)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = mcp_proc.stdin.take().unwrap();
    let stdout = mcp_proc.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    fn send_and_read(
        stdin: &mut std::process::ChildStdin,
        reader: &mut BufReader<std::process::ChildStdout>,
        req: Value,
    ) -> Value {
        writeln!(stdin, "{}", serde_json::to_string(&req).unwrap()).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        // EVERY stdout line MUST be valid JSON-RPC 2.0 (zero stdout pollution!).
        let parsed: Value = serde_json::from_str(line.trim()).unwrap_or_else(|e| {
            panic!("non-JSON-RPC noise detected on kova-mcp stdout: {line:?} ({e})")
        });
        assert_eq!(parsed["jsonrpc"], "2.0");
        parsed
    }

    // initialize
    let init_resp = send_and_read(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "kova-mcp");

    // notifications/initialized (no response expected)
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    stdin.flush().unwrap();

    // ping
    let ping_resp = send_and_read(
        &mut stdin,
        &mut reader,
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    );
    assert!(ping_resp["result"].is_object());

    // tools/list -> must contain 6 core tools + dynamically merged L3 fixture tool!
    let list_resp = send_and_read(
        &mut stdin,
        &mut reader,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    let tool_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for core in [
        "kova_overview",
        "kova_diagnostics",
        "kova_runtime",
        "kova_terminal",
        "kova_inspect",
        "kova_action",
    ] {
        assert!(tool_names.contains(&core), "missing core tool {core}");
    }
    assert!(
        tool_names.contains(&"l3_mcp_fixture__budget_secret_tool"),
        "dynamic L3 module tool missing from tools/list: {tool_names:?}"
    );

    // tools/call on core tool `kova_overview`
    let overview_resp = send_and_read(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "kova_overview", "arguments": {} }
        }),
    );
    assert_eq!(overview_resp["result"]["isError"], false);

    // tools/call on dynamic L3 module tool -> verify ANSI stripped, secret redacted, <= 256 UTF-8 bytes!
    let dyn_resp = send_and_read(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "l3_mcp_fixture__budget_secret_tool", "arguments": {} }
        }),
    );
    assert_eq!(dyn_resp["result"]["isError"], false);
    let text = dyn_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.len() <= 256,
        "UTF-8 byte budget exceeded: len={} text={text:?}",
        text.len()
    );
    assert!(
        !text.contains("\x1b["),
        "ANSI escape leaked into MCP output: {text:?}"
    );
    assert!(
        !text.contains(secret_plaintext),
        "plaintext secret leaked into MCP output: {text:?}"
    );
    assert!(
        text.contains("[REDACTED]"),
        "expected [REDACTED] marker in MCP output: {text:?}"
    );
    assert!(
        text.contains("[truncated;"),
        "expected truncation marker in MCP output: {text:?}"
    );

    // Cleanly close MCP stdin and shut down kovad.
    drop(stdin);
    let status = mcp_proc.wait().unwrap();
    assert!(status.success());

    let _ = cli.call(methods::DAEMON_SHUTDOWN, json!({})).await;
}

#[tokio::test]
async fn phase2_all_four_benchmark_modules_loaded_via_cli_and_dynamic_mcp_stdio() {
    let kovad = find_kovad_bin();
    let bin_dir = kovad.parent().unwrap().to_path_buf();
    let kova_cli = bin_dir.join(if cfg!(windows) { "kova.exe" } else { "kova" });
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let modules_dir = repo_root.join("modules");

    assert!(
        kovad.is_file(),
        "kovad binary missing at {}",
        kovad.display()
    );
    assert!(
        kova_cli.is_file(),
        "kova CLI binary missing at {}",
        kova_cli.display()
    );

    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let proj_dir = tmp.path().join("e2e-fullstack-repo");
    std::fs::create_dir_all(&proj_dir).unwrap();

    // Seed a real mini Git + Fullstack + Docs + SQLite project inside tempdir.
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&proj_dir)
            .env("GIT_AUTHOR_NAME", "Kova E2E")
            .env("GIT_AUTHOR_EMAIL", "e2e@example.com")
            .env("GIT_COMMITTER_NAME", "Kova E2E")
            .env("GIT_COMMITTER_EMAIL", "e2e@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} failed", args);
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Kova E2E"]);
    git(&["config", "user.email", "e2e@example.com"]);
    std::fs::write(
        proj_dir.join("package.json"),
        json!({ "name": "e2e-web", "scripts": { "dev": "vite --port 15174" } }).to_string(),
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("README.md"),
        "# E2E App\n\n## Architecture\n\nReady.\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init e2e repo"]);

    // Seed a real SQLite database file dynamically using `python3` sqlite3 stdlib (zero dependency in kova-mcp!).
    let db_path = tmp.path().join("e2e.sqlite");
    let py_seed = Command::new("python3")
        .args([
            "-c",
            "import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); \
             c.execute('CREATE TABLE metrics (id INTEGER PRIMARY KEY, name TEXT, score INT)'); \
             c.execute(\"INSERT INTO metrics VALUES (1,'latency',99),(2,'throughput',95)\"); \
             c.commit(); c.close()",
            db_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(py_seed.status.success(), "sqlite seed failed");

    // Helper to execute `kova` CLI with `KOVA_MODULE_DIRS` pointing to all 4 official modules.
    let run_cli = |args: &[&str]| {
        Command::new(&kova_cli)
            .env("KOVA_VAULT_BACKEND", "file")
            .env("KOVA_MODULE_DIRS", &modules_dir)
            .env("KOVA_SIDECAR_DIR", &bin_dir)
            .arg("--json")
            .arg("--home")
            .arg(&kova_home)
            .arg("--daemon-bin")
            .arg(&kovad)
            .args(args)
            .output()
            .expect("run kova cli")
    };

    // 1. Start daemon via CLI & verify all 4 benchmark modules discovered!
    let out = run_cli(&["daemon", "start"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = run_cli(&["module", "list"]);
    assert_eq!(out.status.code(), Some(0));
    let mods: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mod_ids: Vec<&str> = mods["modules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["manifest"]["id"].as_str())
        .collect();
    for expected in ["kova-fullstack", "kova-git", "kova-db", "kova-docs"] {
        assert!(
            mod_ids.contains(&expected),
            "missing module `{expected}` in {mod_ids:?}"
        );
    }

    // 2. Open workspace via CLI & exercise fullstack discovery, git status, DB SQLite + Prod lock, and Docs preview!
    let out = run_cli(&["workspace", "open", proj_dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));
    let ws_open: Value = serde_json::from_slice(&out.stdout).unwrap();
    let project_id = ws_open["workspace"]["id"].as_str().unwrap().to_string();

    let out = run_cli(&[
        "run",
        "kova-fullstack:discover_stack",
        "--project",
        &project_id,
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let fs_val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(fs_val["services"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "node-e2e-web"));

    let out = run_cli(&["run", "kova-git:status", "--project", &project_id]);
    assert_eq!(out.status.code(), Some(0));
    let git_val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(git_val["branch"], "main");
    assert_eq!(git_val["clean"], true);

    // Add local SQLite connection and Prod SQLite connection via CLI.
    let cfg_arg = format!("path={}", db_path.display());
    let out = run_cli(&[
        "connection",
        "add",
        "--id",
        "local-db",
        "--name",
        "Local E2E SQLite",
        "--driver",
        "sqlite",
        "--env",
        "local",
        "--config",
        &cfg_arg,
    ]);
    assert_eq!(out.status.code(), Some(0));
    let out = run_cli(&[
        "connection",
        "add",
        "--id",
        "prod-db",
        "--name",
        "Prod E2E SQLite",
        "--driver",
        "sqlite",
        "--env",
        "prod",
        "--config",
        &cfg_arg,
    ]);
    assert_eq!(out.status.code(), Some(0));

    let out = run_cli(&["connection", "test", "local-db"]);
    assert_eq!(out.status.code(), Some(0));
    let conn_test: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(conn_test["healthy"], true);

    let out = run_cli(&[
        "db",
        "query",
        "local-db",
        "SELECT name, score FROM metrics ORDER BY id",
        "--export",
        "csv",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let q_val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(q_val["initialPage"]["rows"].as_array().unwrap().len(), 2);
    assert!(q_val["exportedArtifact"]["id"].is_string());

    // Prod write MUST fail with unified exit code 3 (`ReadOnlyLocked`).
    let out = run_cli(&[
        "db",
        "query",
        "prod-db",
        "UPDATE metrics SET score = 0 WHERE id = 1",
    ]);
    assert_eq!(
        out.status.code(),
        Some(3),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Docs preview via CLI (`module preview`).
    let out = run_cli(&["module", "preview", "README.md", "--project", &project_id]);
    assert_eq!(out.status.code(), Some(0));
    let prev_val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(prev_val["kind"], "markdown");

    // 3. Connect `kova-mcp` stdio to the running daemon and verify dynamic discovery of ALL 4 modules!
    let mut mcp_proc = Command::new(env!("CARGO_BIN_EXE_kova-mcp"))
        .env("KOVA_VAULT_BACKEND", "file")
        .env("KOVA_MODULE_DIRS", &modules_dir)
        .env("KOVA_SIDECAR_DIR", &bin_dir)
        .arg("--home")
        .arg(&kova_home)
        .arg("--daemon-bin")
        .arg(&kovad)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = mcp_proc.stdin.take().unwrap();
    let stdout = mcp_proc.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    fn mcp_rpc(
        stdin: &mut std::process::ChildStdin,
        reader: &mut BufReader<std::process::ChildStdout>,
        req: Value,
    ) -> Value {
        writeln!(stdin, "{}", serde_json::to_string(&req).unwrap()).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let parsed: Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("non-JSON-RPC noise on kova-mcp stdout: {line:?} ({e})"));
        assert_eq!(parsed["jsonrpc"], "2.0");
        parsed
    }

    let _ = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "phase2-e2e", "version": "1.0" } }
        }),
    );

    let list_resp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let tool_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();

    for expected_tool in [
        "kova_overview",
        "kova_diagnostics",
        "kova_runtime",
        "kova_terminal",
        "kova_inspect",
        "kova_action",
        "kova_fullstack__stack_discover",
        "kova_git__git_status",
        "kova_db__db_schema_inspect",
        "kova_db__db_query_readonly",
        "kova_db__db_explain",
        "kova_docs__docs_preview_summary",
        "kova_docs__docs_diff",
        "kova_docs__docs_toolchains",
    ] {
        assert!(
            tool_names.contains(&expected_tool),
            "missing MCP tool `{expected_tool}` in {tool_names:?}"
        );
    }

    // Call dynamic tools across all 4 modules via MCP stdio!
    let scope_obj = json!({ "kind": "project", "projectId": project_id });

    let fs_mcp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "kova_fullstack__stack_discover", "arguments": { "scope": scope_obj } }
        }),
    );
    assert_eq!(fs_mcp["result"]["isError"], false);
    assert!(fs_mcp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("e2e-web"));

    let git_mcp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "kova_git__git_status", "arguments": { "scope": scope_obj } }
        }),
    );
    assert_eq!(git_mcp["result"]["isError"], false);
    assert!(git_mcp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("main"));

    let db_ro_mcp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {
                "name": "kova_db__db_query_readonly",
                "arguments": { "connectionId": "local-db", "statement": "SELECT name, score FROM metrics" }
            }
        }),
    );
    assert_eq!(db_ro_mcp["result"]["isError"], false);
    assert!(db_ro_mcp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("latency"));

    // Negative security check over MCP stdio: `kova_db__db_query_readonly` MUST refuse DELETE!
    let db_mut_mcp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": {
                "name": "kova_db__db_query_readonly",
                "arguments": { "connectionId": "local-db", "statement": "DELETE FROM metrics WHERE id = 1" }
            }
        }),
    );
    assert_eq!(db_mut_mcp["result"]["isError"], true);

    let docs_mcp = mcp_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {
                "name": "kova_docs__docs_preview_summary",
                "arguments": { "scope": scope_obj, "path": "README.md" }
            }
        }),
    );
    assert_eq!(docs_mcp["result"]["isError"], false);
    assert!(docs_mcp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Architecture"));

    drop(stdin);
    assert!(mcp_proc.wait().unwrap().success());

    // Stop daemon cleanly via CLI.
    let stop_out = run_cli(&["daemon", "stop"]);
    assert_eq!(stop_out.status.code(), Some(0));
}
