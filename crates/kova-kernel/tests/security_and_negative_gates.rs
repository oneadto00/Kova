use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use kova_kernel::hub::connection::ConnectionCreateInput;
use kova_kernel::security::vault::{Redactor, SecretVault};
use kova_kernel::session::query::QueryDriverRouter;
use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::dag::ServiceSpec;
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcError, RpcErrorCode};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::security::RiskLevel;
use kova_protocol::session::{QueryExecOpts, QueryExecReq, QuerySessionMode, TxOp};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

async fn raw_http_request(addr: std::net::SocketAddr, req: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn preview_bridge_rejects_traversal_symlink_escape_bad_token_and_non_get_methods() {
    let tmp = tempfile::tempdir().unwrap();
    let ws_root = tmp.path().join("workspace");
    let outside_dir = tmp.path().join("outside");
    std::fs::create_dir_all(&ws_root).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let safe_file = ws_root.join("report.html");
    std::fs::write(&safe_file, b"<h1>Safe Preview</h1>").unwrap();

    let secret_outside = outside_dir.join("host_secret.txt");
    std::fs::write(&secret_outside, b"TOP_SECRET_OUTSIDE_WORKSPACE").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret_outside, ws_root.join("escape_link.txt")).unwrap();

    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let ws = kernel
        .hub
        .workspaces
        .open_workspace(&ws_root, Vec::new())
        .unwrap();
    let art = kernel
        .hub
        .artifacts
        .register(
            ExecutionScope::Project {
                project_id: ws.id.clone(),
            },
            "html-report",
            "text/html",
            &safe_file,
            "op-1",
            BTreeMap::new(),
        )
        .unwrap();

    let addr = kernel.hub.preview_bridge.addr();
    let tok = kernel.hub.preview_bridge.session_token().to_string();

    // 1. Valid GET on registered artifact -> 200 OK with CSP sandbox.
    let ok_resp = raw_http_request(
        addr,
        &format!(
            "GET /artifacts/{}?token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            art.id
        ),
    )
    .await;
    assert!(ok_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(ok_resp.contains("Content-Security-Policy: sandbox"));
    assert!(ok_resp.contains("<h1>Safe Preview</h1>"));

    // 2. Valid HEAD on workspace file -> 200 OK with empty body.
    let head_resp = raw_http_request(
        addr,
        &format!(
            "HEAD /workspace/{}/report.html HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Kova-Token: {tok}\r\n\r\n",
            ws.id
        ),
    )
    .await;
    assert!(head_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(!head_resp.contains("<h1>Safe Preview</h1>"));

    // 3. Wrong / missing token -> 403 Forbidden.
    let bad_tok = raw_http_request(
        addr,
        &format!(
            "GET /artifacts/{}?token=wrongtoken HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            art.id
        ),
    )
    .await;
    assert!(bad_tok.starts_with("HTTP/1.1 403 Forbidden"));

    // 4. Non-GET/HEAD HTTP methods -> 405 Method Not Allowed.
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        let resp = raw_http_request(
            addr,
            &format!(
                "{method} /artifacts/{}?token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                art.id
            ),
        )
        .await;
        assert!(
            resp.starts_with("HTTP/1.1 405 Method Not Allowed"),
            "method {method} should return 405, got {resp}"
        );
    }

    // 5. Raw `../` and percent-encoded `%2e%2e` path traversal -> 403 Forbidden.
    let trav1 = raw_http_request(
        addr,
        &format!(
            "GET /workspace/{}/../outside/host_secret.txt?token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            ws.id
        ),
    )
    .await;
    assert!(trav1.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(!trav1.contains("TOP_SECRET_OUTSIDE_WORKSPACE"));

    let trav2 = raw_http_request(
        addr,
        &format!(
            "GET /workspace/{}/%2e%2e/outside/host_secret.txt?token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            ws.id
        ),
    )
    .await;
    assert!(trav2.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(!trav2.contains("TOP_SECRET_OUTSIDE_WORKSPACE"));

    // 6. Symlink escaping workspace boundary -> 403 Forbidden.
    #[cfg(unix)]
    {
        let sym_resp = raw_http_request(
            addr,
            &format!(
                "GET /workspace/{}/escape_link.txt?token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                ws.id
            ),
        )
        .await;
        assert!(sym_resp.starts_with("HTTP/1.1 403 Forbidden"));
        assert!(!sym_resp.contains("TOP_SECRET_OUTSIDE_WORKSPACE"));
    }

    kernel.shutdown().await;
}

#[tokio::test]
async fn secret_vault_encryption_and_zero_plaintext_leak_across_logs_audit_and_mcp() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let secret_plaintext = "SUPER_SECRET_DB_PASS_998123";

    let kernel = KovaKernel::boot(KernelConfig::for_home(kova_home.clone()))
        .await
        .unwrap();

    kernel
        .security
        .vault
        .set("prod_db_pw", Zeroizing::new(secret_plaintext.to_string()))
        .unwrap();

    // 1. Encrypted vault.enc on disk must NEVER contain plaintext secret.
    let raw_vault = std::fs::read_to_string(kova_home.join("vault.enc")).unwrap();
    assert!(!raw_vault.contains(secret_plaintext));

    // Re-open Vault from encrypted disk and verify roundtrip decryption.
    let reloaded = SecretVault::open(&kova_home, Redactor::new()).unwrap();
    assert_eq!(
        reloaded.get("prod_db_pw").unwrap().unwrap().as_str(),
        secret_plaintext
    );

    // 2. Inject secret into a service env via `${secret:prod_db_pw}` that echoes it to stdout.
    let mut env = BTreeMap::new();
    env.insert("INJECTED_PW".into(), "${secret:prod_db_pw}".into());
    kernel
        .dag
        .services
        .register(ServiceSpec {
            id: "leaky-svc".into(),
            name: "Leaky Service".into(),
            scope: ExecutionScope::global(),
            exe: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "echo \"connecting with $INJECTED_PW\"; sleep 10".into(),
            ],
            cwd: None,
            env,
            secret_refs: vec!["prod_db_pw".into()],
            ports: Vec::new(),
            dependencies: Vec::new(),
            health_probe: None,
            auto_restart: false,
            stop_timeout_ms: 1000,
        })
        .unwrap();

    kernel.dag.services.up(Some("leaky-svc")).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    // 3. Log ring must redact the echoed secret.
    let logs = kernel
        .telemetry
        .log_ring
        .tail(None, Some("service:leaky-svc"), 20, true);
    assert!(!logs.is_empty());
    let joined_logs: String = logs
        .iter()
        .map(|l| l.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined_logs.contains("[REDACTED]"), "logs={joined_logs}");
    assert!(!joined_logs.contains(secret_plaintext));

    // 4. Audit log must redact any secret passed into target or details.
    kernel
        .security
        .audit
        .record(
            "cli",
            ClientKind::CliInteractive,
            ExecutionScope::global(),
            "connect",
            &format!("postgres://admin:{secret_plaintext}@db:5432/app"),
            EnvTier::Local,
            RiskLevel::Read,
            "ok",
            5,
            None,
            Some(&format!("token={secret_plaintext}")),
        )
        .unwrap();
    let audit = kernel.security.audit.list(10).unwrap();
    let audit_json = serde_json::to_string(&audit).unwrap();
    assert!(!audit_json.contains(secret_plaintext));
    assert!(audit_json.contains("[REDACTED]"));

    // 5. MCP responses must never leak plaintext secrets.
    let mcp_logs = kernel
        .dispatch_rpc(
            ClientKind::McpAgent,
            methods::MCP_RUNTIME,
            json!({ "action": "logs", "source": "service:leaky-svc", "limit": 20 }),
        )
        .await
        .unwrap();
    let mcp_str = mcp_logs.to_string();
    assert!(!mcp_str.contains(secret_plaintext));
    assert!(mcp_str.contains("[REDACTED]"));

    kernel.shutdown().await;
}

struct StubQueryRouter;

impl QueryDriverRouter for StubQueryRouter {
    fn invoke_driver<'a>(
        &'a self,
        _driver_id: &'a str,
        method: &'a str,
        _params: Value,
        _env_tier: EnvTier,
        _risk: RiskLevel,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
        Box::pin(async move {
            match method {
                "query.classify" => Ok(json!({ "risk": "read" })),
                "query.execute" => Ok(json!({
                    "executionId": "exec-stub-1",
                    "affectedRows": 1,
                    "initialPage": {
                        "columns": [{"name": "ok", "dataType": "int", "nullable": false}],
                        "rows": [[1]],
                        "truncated": false
                    }
                })),
                "query.tx" => Ok(json!({ "ok": true })),
                _ => Ok(json!({})),
            }
        })
    }
}

#[tokio::test]
async fn env_tier_gates_block_staging_prod_writes_and_forbid_mcp_self_approval() {
    let tmp = tempfile::tempdir().unwrap();
    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let local_conn = kernel
        .hub
        .connections
        .add(ConnectionCreateInput {
            id: Some("conn-local".into()),
            name: "Local DB".into(),
            driver: "stub".into(),
            env_tier: EnvTier::Local,
            config: BTreeMap::new(),
            secret_refs: Vec::new(),
            tags: Vec::new(),
            discovered_from: None,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
        })
        .unwrap();

    let staging_conn = kernel
        .hub
        .connections
        .add(ConnectionCreateInput {
            id: Some("conn-staging".into()),
            name: "Staging DB".into(),
            driver: "stub".into(),
            env_tier: EnvTier::Staging,
            config: BTreeMap::new(),
            secret_refs: Vec::new(),
            tags: Vec::new(),
            discovered_from: None,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
        })
        .unwrap();

    let prod_conn = kernel
        .hub
        .connections
        .add(ConnectionCreateInput {
            id: Some("conn-prod".into()),
            name: "Prod DB".into(),
            driver: "stub".into(),
            env_tier: EnvTier::Prod,
            config: BTreeMap::new(),
            secret_refs: Vec::new(),
            tags: Vec::new(),
            discovered_from: None,
            allow_prod_destructive: false,
            mcp_authorized_prod_read: false,
        })
        .unwrap();

    let router = StubQueryRouter;

    // 1. Prod blocks Mutate and Destructive by default for Desktop/CLI.
    let prod_sess = kernel
        .session
        .query
        .open(
            ClientKind::DesktopTrusted,
            &prod_conn.id,
            QuerySessionMode::ReadWrite,
        )
        .unwrap();
    assert_eq!(prod_sess.mode, QuerySessionMode::ReadOnly);

    let err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            QueryExecReq {
                session_id: prod_sess.session_id.clone(),
                statement: "UPDATE users SET active = 0 WHERE id = 1".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, RpcErrorCode::ReadOnlyLocked);

    let drop_err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            QueryExecReq {
                session_id: prod_sess.session_id.clone(),
                statement: "DROP TABLE users".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(drop_err.code, RpcErrorCode::Unauthorized);

    // Unlock Prod session: Mutate still blocked without explicit BEGIN transaction!
    kernel
        .session
        .query
        .unlock(ClientKind::DesktopTrusted, &prod_sess.session_id, 120)
        .unwrap();
    let no_tx_err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            QueryExecReq {
                session_id: prod_sess.session_id.clone(),
                statement: "UPDATE users SET active = 0 WHERE id = 1".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(no_tx_err.code, RpcErrorCode::ReadOnlyLocked);

    // Begin explicit TX on Prod -> now requires explicit approval!
    kernel
        .session
        .query
        .tx(
            ClientKind::DesktopTrusted,
            &prod_sess.session_id,
            TxOp::Begin,
            &router,
        )
        .await
        .unwrap();
    let apr_err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            QueryExecReq {
                session_id: prod_sess.session_id.clone(),
                statement: "UPDATE users SET active = 0 WHERE id = 1".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(apr_err.code, RpcErrorCode::ApprovalRequired);

    // 2. Staging blocks MCP writes unconditionally & MCP cannot open unauthorized Prod connections.
    let mcp_prod_open = kernel
        .session
        .query
        .open(
            ClientKind::McpAgent,
            &prod_conn.id,
            QuerySessionMode::ReadOnly,
        )
        .unwrap_err();
    assert_eq!(mcp_prod_open.code, RpcErrorCode::Unauthorized);

    let mcp_staging_sess = kernel
        .session
        .query
        .open(
            ClientKind::McpAgent,
            &staging_conn.id,
            QuerySessionMode::ReadOnly,
        )
        .unwrap();
    let mcp_staging_write = kernel
        .session
        .query
        .execute(
            ClientKind::McpAgent,
            QueryExecReq {
                session_id: mcp_staging_sess.session_id.clone(),
                statement: "DELETE FROM logs".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(mcp_staging_write.code, RpcErrorCode::Unauthorized);

    // MCP cannot unlock any session.
    let mcp_unlock = kernel
        .session
        .query
        .unlock(ClientKind::McpAgent, &mcp_staging_sess.session_id, 60)
        .unwrap_err();
    assert_eq!(mcp_unlock.code, RpcErrorCode::Unauthorized);

    // 3. MCP on Local Mutate generates approvalId, CANNOT self-approve, succeeds only after Desktop approves.
    let mcp_local_sess = kernel
        .session
        .query
        .open(
            ClientKind::McpAgent,
            &local_conn.id,
            QuerySessionMode::ReadOnly,
        )
        .unwrap();
    let mcp_apr_err = kernel
        .session
        .query
        .execute(
            ClientKind::McpAgent,
            QueryExecReq {
                session_id: mcp_local_sess.session_id.clone(),
                statement: "INSERT INTO items VALUES (1)".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            &router,
        )
        .await
        .unwrap_err();
    assert_eq!(mcp_apr_err.code, RpcErrorCode::ApprovalRequired);
    let approval_id = mcp_apr_err
        .data
        .unwrap()
        .get("approvalId")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();

    // Negative security invariant: MCP self-approval MUST return Unauthorized.
    let self_approve = kernel
        .dispatch_rpc(
            ClientKind::McpAgent,
            methods::APPROVAL_DECIDE,
            json!({ "approvalId": approval_id, "approve": true }),
        )
        .await
        .unwrap_err();
    assert_eq!(self_approve.code, RpcErrorCode::Unauthorized);

    // DesktopTrusted approves -> now MCP execution with bound approvalId succeeds.
    kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            methods::APPROVAL_DECIDE,
            json!({ "approvalId": approval_id, "approve": true }),
        )
        .await
        .unwrap();

    let exec_ok = kernel
        .session
        .query
        .execute(
            ClientKind::McpAgent,
            QueryExecReq {
                session_id: mcp_local_sess.session_id.clone(),
                statement: "INSERT INTO items VALUES (1)".into(),
                params: Vec::new(),
                opts: QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: Some(approval_id),
            },
            &router,
        )
        .await
        .unwrap();
    assert_eq!(exec_ok.affected_rows, Some(1));

    kernel.shutdown().await;
}
