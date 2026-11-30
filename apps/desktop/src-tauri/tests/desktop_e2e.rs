//! End-to-end thin-client integration tests verifying Kova v2 Phase 3 acceptance criteria
//! strictly through `kova-protocol` + `kova-ipc` against a real `kovad` daemon process.

use std::path::PathBuf;
use std::time::Duration;

use kova_ipc::{IpcClient, IpcEndpoint, IpcError, SpawnConfig};
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcErrorCode};
use serde_json::json;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn find_target_binary(name: &str) -> Option<PathBuf> {
    let bin = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let debug_bin = workspace_root().join("target").join("debug").join(&bin);
    if debug_bin.is_file() {
        return Some(debug_bin);
    }
    let release_bin = workspace_root().join("target").join("release").join(&bin);
    if release_bin.is_file() {
        return Some(release_bin);
    }
    None
}

#[tokio::test]
async fn desktop_thin_client_e2e_survival_safety_gate_and_graceful_quit() {
    let Some(kovad_bin) = find_target_binary("kovad") else {
        eprintln!("skipping live kovad e2e (kovad binary not yet built in target/debug)");
        return;
    };

    // Ensure official modules are discoverable by spawned kovad.
    let modules_dir = workspace_root().join("modules");
    std::env::set_var("KOVA_MODULE_DIRS", &modules_dir);

    let tmp_home = tempfile::tempdir().expect("temp KOVA_HOME");
    let ws_dir = tempfile::tempdir().expect("temp workspace");
    let html_path = ws_dir.path().join("sandbox-check.html");
    std::fs::write(
        &html_path,
        "<!doctype html><html><body><script>window.__TAURI__</script><p>safe</p></body></html>",
    )
    .expect("write test html");

    let cfg = SpawnConfig {
        kova_home: tmp_home.path().to_path_buf(),
        endpoint: IpcEndpoint::default_for_home(tmp_home.path()),
        daemon_bin: Some(kovad_bin),
        startup_timeout: Duration::from_secs(10),
    };

    // 1. Connect as DesktopTrusted (auto-spawns detached kovad)
    let client1 = IpcClient::connect_or_spawn(ClientKind::DesktopTrusted, cfg.clone())
        .await
        .expect("auto-spawn and connect to kovad");
    let status1 = client1
        .call(methods::DAEMON_STATUS, json!({}))
        .await
        .expect("daemon.status");
    let daemon_pid = status1["pid"].as_u64().expect("daemon pid");
    let initial_seq = status1["eventSeq"].as_u64().unwrap_or(0);

    // Open temp workspace
    let ws_res = client1
        .call(
            methods::WORKSPACE_OPEN,
            json!({ "path": ws_dir.path().to_string_lossy() }),
        )
        .await
        .expect("workspace.open");
    let ws_id = ws_res["workspace"]["id"]
        .as_str()
        .expect("workspace id")
        .to_string();

    // Register & start a lightweight managed service (`sleep 60` on Unix)
    #[cfg(unix)]
    let (svc_exe, svc_args) = ("/bin/sleep", vec!["60"]);
    #[cfg(windows)]
    let (svc_exe, svc_args) = ("cmd.exe", vec!["/C", "ping -n 60 127.0.0.1 >nul"]);

    client1
        .call(
            methods::SERVICE_REGISTER,
            json!({
                "id": "e2e-worker",
                "name": "E2E Background Worker",
                "scope": { "kind": "project", "projectId": ws_id },
                "exe": svc_exe,
                "args": svc_args,
                "stopTimeoutMs": 400
            }),
        )
        .await
        .expect("service.register");
    let up_res = client1
        .call(methods::SERVICE_UP, json!({ "id": "e2e-worker" }))
        .await
        .expect("service.up");
    let svc_pid = up_res["services"][0]["pid"]
        .as_u64()
        .expect("running service pid");

    // Create a persistent PTY session & send echo marker
    let pty = client1
        .call(
            methods::PTY_CREATE,
            json!({
                "scope": { "kind": "global" },
                "title": "e2e-pty",
                "cols": 100,
                "rows": 30,
                "rawPty": true
            }),
        )
        .await
        .expect("pty.create");
    let pty_id = pty["sessionId"]
        .as_str()
        .expect("pty sessionId")
        .to_string();
    client1
        .call(
            methods::PTY_WRITE,
            json!({ "sessionId": pty_id, "data": "echo KOVA_E2E_PTY_OK\n" }),
        )
        .await
        .expect("pty.write");
    tokio::time::sleep(Duration::from_millis(300)).await;

    // 2. Simulate closing desktop window (drop client1 without daemon.shutdown)
    drop(client1);
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Reopen desktop client and verify service, PTY snapshot, and seq stream survive!
    let client2 = IpcClient::connect_or_spawn(ClientKind::DesktopTrusted, cfg.clone())
        .await
        .expect("reconnect to existing kovad");
    let status2 = client2
        .call(methods::DAEMON_STATUS, json!({}))
        .await
        .expect("daemon.status after reconnect");
    assert_eq!(status2["pid"].as_u64(), Some(daemon_pid));

    let svcs = client2
        .call(methods::SERVICE_LIST, json!({}))
        .await
        .expect("service.list");
    assert_eq!(svcs["services"][0]["state"], "running");
    assert_eq!(svcs["services"][0]["pid"].as_u64(), Some(svc_pid));

    let snap = client2
        .call(methods::PTY_SNAPSHOT, json!({ "sessionId": pty_id }))
        .await
        .expect("pty.snapshot after reopen");
    assert_eq!(snap["cols"], 100);
    assert_eq!(snap["rows"], 30);

    let sub = client2
        .subscribe_events(initial_seq + 1)
        .await
        .expect("seq event resubscribe");
    assert!(!sub.cursor_expired);

    // 3. Prod DB Read-Only Lock + Cross-Client MCP Approval Enforcement
    if find_target_binary("kova-db-sidecar").is_some() {
        let db_file = ws_dir.path().join("prod.sqlite");
        let prod_conn = client2
            .call(
                methods::CONNECTION_ADD,
                json!({
                    "name": "prod-sqlite",
                    "driver": "sqlite",
                    "envTier": "prod",
                    "config": { "path": db_file.to_string_lossy() },
                    "secretRefs": []
                }),
            )
            .await
            .expect("connection.add prod");
        let conn_id = prod_conn["id"].as_str().expect("conn id");

        let qsess = client2
            .call(
                methods::QUERY_SESSION_OPEN,
                json!({ "connectionId": conn_id, "mode": "readWrite" }),
            )
            .await
            .expect("query.session.open");
        // Prod ALWAYS forces initial ReadOnly mode regardless of requested mode!
        assert_eq!(qsess["mode"], "readOnly");
        let qsid = qsess["sessionId"].as_str().expect("query sessionId");

        // Read query works immediately
        let read_res = client2
            .call(
                methods::QUERY_EXECUTE,
                json!({
                    "sessionId": qsid,
                    "statement": "SELECT 42 AS answer",
                    "opts": { "maxRows": 50, "readOnlyGuard": true }
                }),
            )
            .await
            .expect("SELECT on prod succeeds");
        assert_eq!(read_res["initialPage"]["rows"][0][0], 42);

        // Mutating query is strictly blocked by ReadOnlyLocked
        let write_err = client2
            .call(
                methods::QUERY_EXECUTE,
                json!({
                    "sessionId": qsid,
                    "statement": "CREATE TABLE blocked_tbl (id INT)",
                    "opts": { "maxRows": 50, "readOnlyGuard": true }
                }),
            )
            .await
            .expect_err("write must be blocked on read-only prod session");
        assert!(matches!(
            write_err,
            IpcError::Rpc(ref e) if e.code == RpcErrorCode::ReadOnlyLocked
        ));

        // Verify MCP client cannot unlock or self-approve
        let mcp_client = IpcClient::connect(cfg.endpoint.clone(), ClientKind::McpAgent)
            .await
            .expect("connect mcp-agent");
        let mcp_unlock_err = mcp_client
            .call(
                methods::QUERY_SESSION_UNLOCK,
                json!({ "sessionId": qsid, "ttlSecs": 120 }),
            )
            .await
            .expect_err("mcp-agent must never unlock prod write access");
        assert!(matches!(
            mcp_unlock_err,
            IpcError::Rpc(ref e) if e.code == RpcErrorCode::Unauthorized
        ));

        // Unlock as DesktopTrusted -> write without approval triggers ApprovalRequired -> MCP cannot approve -> DesktopTrusted denies
        client2
            .call(
                methods::QUERY_SESSION_UNLOCK,
                json!({ "sessionId": qsid, "ttlSecs": 120 }),
            )
            .await
            .expect("desktop-trusted unlock");
        client2
            .call(
                methods::QUERY_TX,
                json!({ "sessionId": qsid, "op": "begin" }),
            )
            .await
            .expect("begin tx on prod");
        let appr_err = client2
            .call(
                methods::QUERY_EXECUTE,
                json!({
                    "sessionId": qsid,
                    "statement": "CREATE TABLE gated_tbl (id INT)",
                    "opts": { "maxRows": 50, "readOnlyGuard": false }
                }),
            )
            .await
            .expect_err("prod mutation requires explicit approval");
        let approval_id = match appr_err {
            IpcError::Rpc(ref e) if e.code == RpcErrorCode::ApprovalRequired => e
                .data
                .as_ref()
                .and_then(|d| d.get("approvalId"))
                .and_then(|v| v.as_str())
                .expect("approvalId")
                .to_string(),
            other => panic!("expected ApprovalRequired, got {other:?}"),
        };

        // MCP client attempting to self-approve must be Unauthorized
        let mcp_decide_err = mcp_client
            .call(
                methods::APPROVAL_DECIDE,
                json!({ "approvalId": approval_id, "approve": true }),
            )
            .await
            .expect_err("mcp-agent must be denied approval.decide");
        assert!(matches!(
            mcp_decide_err,
            IpcError::Rpc(ref e) if e.code == RpcErrorCode::Unauthorized
        ));

        // DesktopTrusted denies cleanly
        let denied = client2
            .call(
                methods::APPROVAL_DECIDE,
                json!({ "approvalId": approval_id, "approve": false }),
            )
            .await
            .expect("desktop-trusted deny approval");
        assert_eq!(denied["decision"], "denied");
    }

    // 4. Preview Bridge returns loopback SafeHtml URL and enforces token + sandbox CSP
    if find_target_binary("kova-docs-sidecar").is_some() {
        let preview_ir = client2
            .call(
                methods::MODULE_PREVIEW,
                json!({
                    "scope": { "kind": "project", "projectId": ws_id },
                    "path": "sandbox-check.html"
                }),
            )
            .await
            .expect("module.preview html");
        assert_eq!(preview_ir["kind"], "safeHtml");
        let url = preview_ir["previewUrl"].as_str().expect("previewUrl");
        assert!(
            url.starts_with("http://127.0.0.1:") && url.contains("token="),
            "unexpected previewUrl: {url}"
        );

        // Verify live PreviewBridge HTTP response headers & token enforcement
        let stripped = url.strip_prefix("http://").unwrap();
        let (host_port, path_and_query) = stripped.split_once('/').unwrap();
        let (path_only, _) = path_and_query.split_once('?').unwrap();

        let authed_resp = http_get_raw(host_port, &format!("/{path_and_query}")).await;
        assert!(
            authed_resp.starts_with("HTTP/1.1 200"),
            "expected 200 from signed previewUrl, got: {authed_resp}"
        );
        assert!(
            authed_resp.contains("Content-Security-Policy: sandbox"),
            "expected sandbox CSP header on preview bridge response"
        );

        let unauthed_resp = http_get_raw(host_port, &format!("/{path_only}")).await;
        assert!(
            unauthed_resp.starts_with("HTTP/1.1 403"),
            "expected 403 without token, got: {unauthed_resp}"
        );
    }

    // 5. Explicit Quit Kova (`daemon.shutdown`) gracefully stops services & daemon with zero orphans
    let shut = client2
        .call(methods::DAEMON_SHUTDOWN, json!({}))
        .await
        .expect("daemon.shutdown");
    assert_eq!(shut["shuttingDown"], true);
    drop(sub);
    drop(client2);

    // Wait briefly and confirm daemon exited cleanly & socket is gone
    let mut daemon_exited = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        if IpcClient::connect(cfg.endpoint.clone(), ClientKind::DesktopTrusted)
            .await
            .is_err()
        {
            daemon_exited = true;
            break;
        }
    }
    assert!(
        daemon_exited,
        "kovad should have exited cleanly after daemon.shutdown"
    );

    // Confirm managed service process (`svc_pid`) was terminated cleanly (zero orphan)
    #[cfg(unix)]
    {
        let mut reaped = false;
        for _ in 0..30 {
            let alive = std::process::Command::new("kill")
                .args(["-0", &svc_pid.to_string()])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                reaped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            reaped,
            "managed service pid={svc_pid} should have been reaped on daemon.shutdown"
        );
    }
}

async fn http_get_raw(host_port: &str, target: &str) -> String {
    use std::io::{Read, Write};
    let addr = host_port.to_string();
    let path = target.to_string();
    tokio::task::spawn_blocking(move || {
        let mut stream = std::net::TcpStream::connect(&addr).expect("connect preview bridge");
        let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).expect("write GET");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read HTTP");
        String::from_utf8_lossy(&buf).into_owned()
    })
    .await
    .expect("http_get_raw join")
}
