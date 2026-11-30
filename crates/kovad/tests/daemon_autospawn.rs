use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use kova_ipc::{IpcClient, IpcEndpoint, SpawnConfig};
use kova_protocol::methods;
use kova_protocol::rpc::ClientKind;
use serde_json::json;

#[tokio::test]
async fn concurrent_autospawn_produces_single_kovad_instance_and_clean_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let endpoint = IpcEndpoint::default_for_home(&kova_home);
    let daemon_bin = PathBuf::from(env!("CARGO_BIN_EXE_kovad"));

    // Launch 6 concurrent clients simultaneously against an unstarted KOVA_HOME.
    let mut handles = Vec::new();
    for _ in 0..6 {
        let cfg = SpawnConfig {
            kova_home: kova_home.clone(),
            endpoint: endpoint.clone(),
            daemon_bin: Some(daemon_bin.clone()),
            startup_timeout: Duration::from_secs(10),
        };
        handles.push(tokio::spawn(async move {
            std::env::set_var("KOVA_VAULT_BACKEND", "file");
            let client = IpcClient::connect_or_spawn(ClientKind::CliInteractive, cfg)
                .await
                .unwrap();
            let pid = client.server_hello().daemon_pid;
            let status = client
                .call(methods::DAEMON_STATUS, json!({}))
                .await
                .unwrap();
            assert_eq!(status["pid"].as_u64().unwrap() as u32, pid);
            pid
        }));
    }

    let mut pids = HashSet::new();
    for h in handles {
        pids.insert(h.await.unwrap());
    }
    assert_eq!(
        pids.len(),
        1,
        "concurrent auto-spawn must produce exactly one kovad PID, got {pids:?}"
    );

    // Verify Unix socket permissions are strictly 0600 and home directory 0700.
    #[cfg(unix)]
    if let IpcEndpoint::UnixSocket(ref sock) = endpoint {
        use std::os::unix::fs::PermissionsExt;
        let sock_mode = std::fs::metadata(sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(sock_mode, 0o600, "kovad.sock must be 0600");
        let dir_mode = std::fs::metadata(&kova_home).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "KOVA_HOME must be 0700");
    }

    // Verify mcp-agent cannot shut down kovad.
    let mcp_client = IpcClient::connect(endpoint.clone(), ClientKind::McpAgent)
        .await
        .unwrap();
    assert!(mcp_client
        .call(methods::DAEMON_SHUTDOWN, json!({}))
        .await
        .is_err());

    // Trusted CLI triggers graceful daemon shutdown.
    let cli_client = IpcClient::connect(endpoint.clone(), ClientKind::CliInteractive)
        .await
        .unwrap();
    let shut = cli_client
        .call(methods::DAEMON_SHUTDOWN, json!({}))
        .await
        .unwrap();
    assert_eq!(shut["shuttingDown"], true);
    drop(cli_client);
    drop(mcp_client);

    // Confirm socket is cleaned up once kovad exits.
    #[cfg(unix)]
    if let IpcEndpoint::UnixSocket(ref sock) = endpoint {
        for _ in 0..30 {
            if !sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!sock.exists(), "kovad.sock should be removed on shutdown");
    }
}
