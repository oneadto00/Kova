use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kova_kernel::hub::connection::ConnectionCreateInput;
use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::methods;
use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::{ClientKind, RpcErrorCode};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::session::{ExportFormat, QueryExecOpts, QueryExecReq, QuerySessionMode};
use serde_json::json;

fn write_l1_fixture(modules_dir: &Path, marker_file: &Path) {
    let dir = modules_dir.join("fixture-l1");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        r#"
id = "fixture-l1"
name = "Fixture L1 Declarative"
version = "0.1.0"
description = "Test L1 declarative module"
runtime = "l1Declarative"
capabilities = ["execRegistered", "fsRead"]

[[contributions.detectors]]
id = "detect-sentinel"
name = "Sentinel Detector"
filePatterns = ["kova-sentinel.txt"]
confidence = 0.95

[[contributions.tasks]]
id = "greet"
name = "Greet"
description = "Vectorized echo"
risk = "read"
[contributions.tasks.command]
exe = "/bin/sh"
args = ["-c", "printf 'HELLO:%s\\nERR_FIXABLE:missing_marker\\n' \"$1\"", "--", "{{{{input.who}}}}"]

[[contributions.diagnostics]]
id = "rule-fixable"
name = "Fixable Error"
pattern = "ERR_FIXABLE:([a-z_]+)"
severity = "error"
summaryTemplate = "Detected fixable issue: $1"
remediationId = "create-marker"

[[contributions.remediators]]
id = "create-marker"
title = "Create missing marker file"
description = "Touches the marker file to resolve issue"
tier = "r1"
risk = "mutate"
[contributions.remediators.command]
exe = "/bin/sh"
args = ["-c", "printf 'fixed' > '{}'" ]
[contributions.remediators.verifyAction]
kind = "runCommand"
exe = "/bin/test"
args = ["-f", "{}"]
"#,
        marker_file.display(),
        marker_file.display()
    );
    std::fs::write(dir.join("module.toml"), manifest).unwrap();
}

fn write_l2_fixture(modules_dir: &Path) {
    let dir = modules_dir.join("fixture-l2");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = r#"
id = "fixture-l2"
name = "Fixture L2 QuickJS"
version = "0.1.0"
description = "Test L2 QuickJS sandbox module"
runtime = "l2QuickJs"
capabilities = ["fsRead", "mcpExpose"]

[runtimeConfig]
entry = "index.js"
maxMemoryMb = 8
timeoutMs = 250

[[contributions.tasks]]
id = "inspect_note"
name = "Inspect Note"
risk = "read"
handler = "inspectNote"

[[contributions.tasks]]
id = "spin_forever"
name = "Infinite Loop"
risk = "read"
handler = "spinForever"

[[contributions.tasks]]
id = "oom_bomb"
name = "OOM Bomb"
risk = "read"
handler = "oomBomb"

[[contributions.previewers]]
id = "note-preview"
extensions = ["note"]
handler = "previewNote"
"#;
    let script = r##"
globalThis.inspectNote = function(ctx) {
  const res = JSON.parse(KovaHost.readFile(ctx.params.file));
  KovaHost.log("info", "L2 read note file: " + ctx.params.file);
  return { ok: true, length: (res.content || "").length, text: res.content };
};

globalThis.previewNote = function(ctx) {
  const res = JSON.parse(KovaHost.readFile(ctx.params.path));
  return {
    kind: "markdown",
    title: "Note Preview",
    content: "# Preview\n\n" + (res.content || "")
  };
};

globalThis.spinForever = function() {
  while (true) {}
};

globalThis.oomBomb = function() {
  const arr = [];
  while (true) {
    arr.push("x".repeat(1024 * 1024));
  }
};
"##;
    std::fs::write(dir.join("module.toml"), manifest).unwrap();
    std::fs::write(dir.join("index.js"), script).unwrap();
}

fn write_l3_fixture(modules_dir: &Path, pid_log: &Path) {
    let dir = modules_dir.join("fixture-l3");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = r#"
id = "fixture-l3"
name = "Fixture L3 Sidecar"
version = "0.1.0"
description = "Test L3 stdio sidecar query driver & MCP tool"
runtime = "l3Sidecar"
capabilities = ["queryDriver", "mcpExpose"]

[runtimeConfig]
entry = "python3"
args = ["-u", "sidecar.py"]
idleTtlSecs = 1
timeoutMs = 5000
maxRestarts = 3

[[contributions.queryDrivers]]
driverId = "fixture-db"
displayName = "Fixture Memory DB"
supportsTransactions = true
supportsExplain = true

[[contributions.mcpTools]]
name = "echo_tool"
description = "Echoes input from L3 sidecar"
risk = "read"
handler = "mcp.echo"
maxOutputBytes = 2048
"#;
    let py = format!(
        r#"import json, os, sys

with open({pid_log:?}, "a") as f:
    f.write(str(os.getpid()) + "\n")

print("sidecar debug message on stderr only", file=sys.stderr, flush=True)

ROWS = [
    [1, "alpha"],
    [2, "beta"],
    [3, "gamma"],
    [4, "delta"],
]
COLS = [
    {{"name": "id", "dataType": "int", "nullable": False}},
    {{"name": "label", "dataType": "text", "nullable": False}},
]

def respond(req_id, result=None, error=None):
    msg = {{"jsonrpc": "2.0", "id": req_id}}
    if error is not None:
        msg["error"] = error
    else:
        msg["result"] = result
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    req_id = req.get("id")
    method = req.get("method")
    params = req.get("params") or {{}}

    if method == "initialize":
        respond(req_id, {{"moduleId": "fixture-l3", "version": "0.1.0", "methods": ["invoke", "health", "shutdown"]}})
    elif method == "health":
        respond(req_id, {{"healthy": True, "details": "pid=" + str(os.getpid())}})
    elif method == "shutdown":
        respond(req_id, {{"ok": True}})
        break
    elif method == "invoke":
        sub = params.get("method")
        sub_params = params.get("params") or {{}}
        if sub == "query.classify":
            respond(req_id, {{"risk": "read"}})
        elif sub == "query.schema.tree":
            respond(req_id, {{"nodes": [{{"id": "tbl:items", "name": "items", "kind": "table", "hasChildren": False}}]}})
        elif sub == "query.execute":
            respond(req_id, {{
                "executionId": "l3-exec-1",
                "affectedRows": 0,
                "initialPage": {{
                    "columns": COLS,
                    "rows": ROWS[:2],
                    "nextCursor": "2",
                    "totalHint": 4,
                    "truncated": True,
                }}
            }})
        elif sub == "query.fetch_page":
            offset = int(sub_params.get("cursor") or 0)
            size = int(sub_params.get("pageSize") or 2)
            chunk = ROWS[offset:offset+size]
            nxt = str(offset + size) if offset + size < len(ROWS) else None
            respond(req_id, {{
                "columns": COLS,
                "rows": chunk,
                "nextCursor": nxt,
                "totalHint": 4,
                "truncated": nxt is not None,
            }})
        elif sub == "query.explain":
            respond(req_id, {{"kind": "markdown", "title": "Plan", "content": "SEQ SCAN items"}})
        elif sub == "mcp.echo":
            respond(req_id, {{"echo": sub_params, "pid": os.getpid()}})
        else:
            respond(req_id, error={{"code": "notFound", "message": f"unknown invoke method {{sub}}"}})
"#,
        pid_log = pid_log.to_string_lossy()
    );
    std::fs::write(dir.join("module.toml"), manifest).unwrap();
    std::fs::write(dir.join("sidecar.py"), py).unwrap();
}

#[tokio::test]
async fn three_tier_module_host_l1_l2_l3_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let modules_dir = kova_home.join("modules");
    let ws_dir = tmp.path().join("project");
    std::fs::create_dir_all(&modules_dir).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    std::fs::write(ws_dir.join("kova-sentinel.txt"), b"present").unwrap();
    std::fs::write(ws_dir.join("hello.note"), b"Sandboxed Note Body").unwrap();

    let marker_file = tmp.path().join("fixed.marker");
    let sidecar_pids_file = tmp.path().join("sidecar_pids.log");

    write_l1_fixture(&modules_dir, &marker_file);
    write_l2_fixture(&modules_dir);
    write_l3_fixture(&modules_dir, &sidecar_pids_file);

    let kernel = KovaKernel::boot(KernelConfig::for_home(kova_home))
        .await
        .unwrap();
    let ws = kernel
        .hub
        .workspaces
        .open_workspace(&ws_dir, Vec::new())
        .unwrap();
    let scope = ExecutionScope::Project {
        project_id: ws.id.clone(),
    };

    // === L1 Declarative Tests ===
    let detections = kernel.host.detect_workspace(&ws_dir);
    assert!(detections.iter().any(|d| d.module_id == "fixture-l1"));

    let l1_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "fixture-l1",
            "greet",
            scope.clone(),
            EnvTier::Local,
            json!({ "who": "KovaV2" }),
            None,
        )
        .await
        .unwrap();
    assert!(l1_res["steps"][0]["stdout"]
        .as_str()
        .unwrap()
        .contains("HELLO:KovaV2"));

    // Run twice to verify diagnostic fingerprint deduplication (`count == 2`).
    let _ = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "fixture-l1",
            "greet",
            scope.clone(),
            EnvTier::Local,
            json!({ "who": "Again" }),
            None,
        )
        .await
        .unwrap();

    let diags = kernel.telemetry.diagnostics.list(Some(&scope), false);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].count, 2);
    assert_eq!(diags[0].remediations.len(), 1);

    // Apply R1 remediation -> executes command -> runs verify_action -> resolves diagnostic!
    let rem_id = diags[0].remediations[0].id.clone();
    let rem_out = kernel
        .dispatch_rpc(
            ClientKind::CliInteractive,
            methods::REMEDIATION_APPLY,
            json!({ "remediationId": rem_id }),
        )
        .await
        .unwrap();
    assert_eq!(rem_out["applied"], true);
    assert_eq!(rem_out["verified"], true);
    assert_eq!(rem_out["resolved"], true);
    assert!(marker_file.exists());
    assert!(kernel
        .telemetry
        .diagnostics
        .list(Some(&scope), false)
        .is_empty());

    // === L2 QuickJS Sandbox Tests ===
    let l2_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "fixture-l2",
            "inspect_note",
            scope.clone(),
            EnvTier::Local,
            json!({ "file": "hello.note" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(l2_res["ok"], true);
    assert_eq!(l2_res["text"], "Sandboxed Note Body");

    // Previewer returning RenderIr::Markdown.
    let preview = kernel
        .host
        .preview(scope.clone(), "hello.note", None)
        .await
        .unwrap();
    match preview {
        RenderIr::Markdown { content, .. } => assert!(content.contains("Sandboxed Note Body")),
        other => panic!("expected RenderIr::Markdown, got {other:?}"),
    }

    // Timeout enforcement in QuickJS sandbox.
    let timeout_err = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "fixture-l2",
            "spin_forever",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(timeout_err.code, RpcErrorCode::Timeout);

    // Memory ceiling enforcement in QuickJS sandbox (must not crash host!).
    let oom_err = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "fixture-l2",
            "oom_bomb",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        oom_err.code,
        RpcErrorCode::Conflict | RpcErrorCode::Internal | RpcErrorCode::Timeout
    ));

    // === L3 stdio Sidecar Tests ===
    // Lazy on-demand spawn: sidecar is NOT running before first invocation.
    assert!(!kernel.host.sidecars.is_running("fixture-l3").await);

    // Verify dynamic MCP tool registered from L3 fixture module.
    let mcp_tools = kernel.host.list_dynamic_mcp_tools();
    assert!(mcp_tools.iter().any(|t| t.name == "fixture_l3__echo_tool"));

    let conn = kernel
        .hub
        .connections
        .add(ConnectionCreateInput {
            id: Some("conn-l3".into()),
            name: "Fixture L3 DB".into(),
            driver: "fixture-db".into(),
            env_tier: EnvTier::Local,
            config: BTreeMap::new(),
            secret_refs: Vec::new(),
            tags: Vec::new(),
            discovered_from: None,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
        })
        .unwrap();

    let sess = kernel
        .session
        .query
        .open(
            ClientKind::CliInteractive,
            &conn.id,
            QuerySessionMode::ReadOnly,
        )
        .unwrap();

    // Schema tree triggers lazy spawn of L3 sidecar.
    let tree = kernel
        .session
        .query
        .schema_tree(&sess.session_id, None, kernel.host.as_ref())
        .await
        .unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].name, "items");
    assert!(kernel.host.sidecars.is_running("fixture-l3").await);

    // Query execute + pagination + export artifact.
    let handle = kernel
        .session
        .query
        .execute(
            ClientKind::CliInteractive,
            QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "SELECT * FROM items".into(),
                params: Vec::new(),
                opts: QueryExecOpts::default(),
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    let page1 = handle.initial_page.unwrap();
    assert_eq!(page1.rows.len(), 2);
    assert_eq!(page1.next_cursor.as_deref(), Some("2"));

    let page2 = kernel
        .session
        .query
        .fetch_page(
            &handle.execution_id,
            page1.next_cursor.as_deref(),
            2,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(page2.rows.len(), 2);
    assert_eq!(page2.next_cursor, None);

    let exported = kernel
        .session
        .query
        .export_artifact(&handle.execution_id, ExportFormat::Csv, None)
        .unwrap();
    assert!(std::fs::read_to_string(&exported.path)
        .unwrap()
        .contains("gamma"));

    // Crash recovery: force-kill the live sidecar PID, then invoke MCP tool -> auto-respawns!
    let pids_before: Vec<u32> = std::fs::read_to_string(&sidecar_pids_file)
        .unwrap()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect();
    assert_eq!(pids_before.len(), 1);
    let first_pid = pids_before[0];
    #[cfg(unix)]
    unsafe {
        let _ = libc::kill(first_pid as libc::pid_t, libc::SIGKILL);
    }
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (echo_val, _) = kernel
        .host
        .call_dynamic_mcp_tool(
            ClientKind::McpAgent,
            "fixture_l3__echo_tool",
            ExecutionScope::global(),
            json!({ "ping": "after-crash" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(echo_val["echo"]["ping"], "after-crash");
    let second_pid = echo_val["pid"].as_u64().unwrap() as u32;
    assert_ne!(
        second_pid, first_pid,
        "crashed sidecar must respawn with new PID"
    );

    // Idle TTL reclamation: idleTtlSecs=1 -> wait ~1.8s -> verify sidecar reaped!
    tokio::time::sleep(Duration::from_millis(1800)).await;
    assert!(
        !kernel.host.sidecars.is_running("fixture-l3").await,
        "idle L3 sidecar should have been reaped after TTL"
    );

    kernel.shutdown().await;
}
