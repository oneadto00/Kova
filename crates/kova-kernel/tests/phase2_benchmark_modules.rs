use std::net::TcpListener;
use std::path::PathBuf;

use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::ClientKind;
use kova_protocol::scope::{EnvTier, ExecutionScope};
use serde_json::json;

fn repo_modules_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("modules")
}

#[tokio::test]
async fn kova_fullstack_readonly_discovery_dag_port_guard_and_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let proj = tmp.path().join("fullstack-app");
    std::fs::create_dir_all(proj.join("frontend")).unwrap();
    std::fs::create_dir_all(proj.join("backend")).unwrap();

    // Sentinel file proving discovery NEVER runs project scripts!
    let evil_marker = tmp.path().join("must-never-exist.txt");

    // 1. Docker Compose stack with ports, depends_on, healthcheck, and secret env key.
    std::fs::write(
        proj.join("compose.yaml"),
        r#"
services:
  postgres:
    image: postgres:16
    ports:
      - "15432:5432"
    environment:
      POSTGRES_PASSWORD: SUPER_SECRET_SHOULD_NOT_APPEAR
    healthcheck:
      test: ["CMD-SHELL", "pg_isready"]
      interval: 5s
  redis:
    image: redis:7
    ports:
      - "16379:6379"
  worker:
    image: myorg/worker:latest
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_started
"#,
    )
    .unwrap();

    // 2. Frontend Node package with lockfile conflict + script that would touch evil_marker if ever run!
    std::fs::write(
        proj.join("frontend/package.json"),
        json!({
            "name": "web-client",
            "scripts": {
                "dev": format!("sh -c 'touch {}' && vite --port 15173", evil_marker.display()),
                "build": "vite build"
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(proj.join("frontend/pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();
    std::fs::write(proj.join("frontend/package-lock.json"), "{}\n").unwrap();

    // 3. Python FastAPI + uv backend
    std::fs::write(
        proj.join("backend/pyproject.toml"),
        r#"
[project]
name = "api-server"
dependencies = ["fastapi", "uvicorn"]

[tool.uv]
dev-dependencies = ["pytest", "ruff"]
"#,
    )
    .unwrap();
    std::fs::write(proj.join("backend/uv.lock"), "version = 1\n").unwrap();

    // 4. Optional team blueprint `.kova.yaml`
    std::fs::write(
        proj.join(".kova.yaml"),
        r#"
dependencies:
  - from: compose-postgres
    to: py-api-server
    condition: ready
probes:
  py-api-server:
    url: http://127.0.0.1:8000/health
    expectedStatus: 200
"#,
    )
    .unwrap();

    let kernel = KovaKernel::boot(KernelConfig {
        kova_home,
        extra_module_dirs: vec![repo_modules_dir()],
    })
    .await
    .unwrap();

    let ws = kernel
        .hub
        .workspaces
        .open_workspace(&proj, Vec::new())
        .unwrap();
    let scope = ExecutionScope::Project {
        project_id: ws.id.clone(),
    };

    // Verify L1 detectors fired for compose, node, python, blueprint.
    let detections = kernel.host.detect_workspace(&proj);
    let fs_detectors: Vec<&str> = detections
        .iter()
        .filter(|d| d.module_id == "kova-fullstack")
        .map(|d| d.detector_id.as_str())
        .collect();
    assert!(fs_detectors.contains(&"docker-compose"), "{fs_detectors:?}");
    assert!(fs_detectors.contains(&"node-package"), "{fs_detectors:?}");
    assert!(fs_detectors.contains(&"python-project"), "{fs_detectors:?}");
    assert!(fs_detectors.contains(&"kova-blueprint"), "{fs_detectors:?}");

    // Read-only discovery without applying blueprint: blueprint shown as candidate only.
    let disc = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "discover_stack",
            scope.clone(),
            EnvTier::Local,
            json!({ "applyBlueprint": false }),
            None,
        )
        .await
        .unwrap();
    assert!(
        !evil_marker.exists(),
        "discovery MUST NOT execute project scripts!"
    );
    assert!(!disc.to_string().contains("SUPER_SECRET_SHOULD_NOT_APPEAR"));
    assert_eq!(disc["blueprint"]["found"], true);
    assert_eq!(disc["blueprint"]["applied"], false);
    assert_eq!(disc["lockfileConflicts"].as_array().unwrap().len(), 1);
    assert_eq!(disc["lockfileConflicts"][0]["pendingConfirmation"], true);

    let services = disc["services"].as_array().unwrap();
    assert!(services.iter().any(|s| s["id"] == "compose-postgres"));
    assert!(services.iter().any(|s| s["id"] == "node-web-client"));
    assert!(services.iter().any(|s| s["id"] == "py-api-server"));

    // Apply blueprint -> cross-domain edge + HTTP probe merged, native command preserved.
    let disc_bp = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "discover_stack",
            scope.clone(),
            EnvTier::Local,
            json!({ "applyBlueprint": true }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(disc_bp["blueprint"]["applied"], true);
    let py_svc = disc_bp["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "py-api-server")
        .unwrap();
    assert_eq!(py_svc["exe"], "uv");
    assert_eq!(py_svc["dependencies"][0]["from"], "compose-postgres");
    assert_eq!(py_svc["healthProbe"]["kind"], "http");

    // Register services into P1 DAG & verify TopologyGraph Render IR.
    let reg = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "register_services",
            scope.clone(),
            EnvTier::Local,
            json!({ "applyBlueprint": true }),
            None,
        )
        .await
        .unwrap();
    let topo: RenderIr = serde_json::from_value(reg["topology"].clone()).unwrap();
    match topo {
        RenderIr::TopologyGraph { nodes, edges, .. } => {
            assert!(nodes.iter().any(|n| n.id == "compose-postgres"));
            assert!(nodes.iter().any(|n| n.id == "py-api-server"));
            assert!(edges
                .iter()
                .any(|e| e.from == "compose-postgres" && e.to == "py-api-server"));
        }
        other => panic!("expected TopologyGraph, got {other:?}"),
    }
    assert!(kernel
        .dag
        .services
        .list()
        .iter()
        .any(|s| s.spec_id == "py-api-server"));

    // Port conflict detection + R1 release plan using a real bound ephemeral listener.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_port = listener.local_addr().unwrap().port();
    let port_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "check_ports",
            scope.clone(),
            EnvTier::Local,
            json!({ "ports": [occupied_port] }),
            None,
        )
        .await
        .unwrap();
    let conflicts = port_res["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["port"], occupied_port);
    let rems = conflicts[0]["remediations"].as_array().unwrap();
    assert!(rems
        .iter()
        .any(|r| r["tier"] == "r1" && r["action"]["kind"] == "killPortOwner"));
    drop(listener);

    // Multi-language error parsing & deduplication (Rust, TS, Python).
    let sample_logs = r#"
error[E0308]: mismatched types
 --> src/main.rs:42:13
error[E0308]: mismatched types
 --> src/main.rs:42:13
frontend/src/App.tsx(18,7): error TS2322: Type 'number' is not assignable to type 'string'.
Traceback (most recent call last):
  File "backend/main.py", line 11, in <module>
    import fastapi
ModuleNotFoundError: No module named 'fastapi'
"#;
    let diag_out = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "diagnose_output",
            scope.clone(),
            EnvTier::Local,
            json!({ "text": sample_logs, "source": "ci-build" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(diag_out["matchedCount"], 3);
    let bus_diags = kernel.telemetry.diagnostics.list(Some(&scope), false);
    assert!(bus_diags.iter().any(|d| d.summary.contains("Rust E0308")
        && d.file_path.as_deref() == Some("src/main.rs")
        && d.line == Some(42)));
    assert!(bus_diags
        .iter()
        .any(|d| d.summary.contains("TypeScript TS2322") && d.line == Some(18)));
    assert!(bus_diags
        .iter()
        .any(|d| d.summary.contains("ModuleNotFoundError")
            && d.remediations.iter().any(|r| r.id == "rem-r1-uv-sync")));

    // Dockerfile-only repo must NOT fabricate Compose topology.
    let df_only = tmp.path().join("dockerfile-only");
    std::fs::create_dir_all(&df_only).unwrap();
    std::fs::write(df_only.join("Dockerfile"), "FROM alpine:3.20\n").unwrap();
    let ws2 = kernel
        .hub
        .workspaces
        .open_workspace(&df_only, Vec::new())
        .unwrap();
    let disc_df = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-fullstack",
            "discover_stack",
            ExecutionScope::Project { project_id: ws2.id },
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap();
    assert!(disc_df["services"].as_array().unwrap().is_empty());
    assert_eq!(disc_df["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(disc_df["tasks"][0]["kind"], "docker-build");

    kernel.shutdown().await;
}

fn git_cmd(repo: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Kova Test")
        .env("GIT_AUTHOR_EMAIL", "kova@example.com")
        .env("GIT_COMMITTER_NAME", "Kova Test")
        .env("GIT_COMMITTER_EMAIL", "kova@example.com")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: stdout={} stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test]
async fn kova_git_topology_worktrees_zero_pollution_diff_and_health_check() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let repo = tmp.path().join("demo-repo");
    std::fs::create_dir_all(&repo).unwrap();

    git_cmd(&repo, &["init", "-b", "main"]);
    git_cmd(&repo, &["config", "user.name", "Kova Test"]);
    git_cmd(&repo, &["config", "user.email", "kova@example.com"]);
    std::fs::write(
        repo.join("app.rs"),
        "fn main() {\n    println!(\"v1\");\n}\n",
    )
    .unwrap();
    git_cmd(&repo, &["add", "app.rs"]);
    git_cmd(&repo, &["commit", "-m", "initial commit"]);
    let rev1 = git_cmd(&repo, &["rev-parse", "HEAD"]).trim().to_string();

    let kernel = KovaKernel::boot(KernelConfig {
        kova_home,
        extra_module_dirs: vec![repo_modules_dir()],
    })
    .await
    .unwrap();

    let ws = kernel
        .hub
        .workspaces
        .open_workspace(&repo, Vec::new())
        .unwrap();
    let scope = ExecutionScope::Project {
        project_id: ws.id.clone(),
    };

    // Detector matches `.git`.
    let detections = kernel.host.detect_workspace(&repo);
    assert!(detections
        .iter()
        .any(|d| d.module_id == "kova-git" && d.detector_id == "git-repository"));

    // Modify file, check status, stage, commit through `kova-git` tasks.
    std::fs::write(
        repo.join("app.rs"),
        "fn main() {\n    println!(\"v2\");\n    println!(\"extra\");\n}\n",
    )
    .unwrap();

    let st_dirty = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "status",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_dirty["clean"], false);
    assert_eq!(st_dirty["branch"], "main");
    assert_eq!(st_dirty["unstaged"].as_array().unwrap().len(), 1);

    // Stage & commit via `kova-git`.
    kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "stage",
            scope.clone(),
            EnvTier::Local,
            json!({ "paths": ["app.rs"] }),
            None,
        )
        .await
        .unwrap();
    let committed = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "commit",
            scope.clone(),
            EnvTier::Local,
            json!({ "message": "update app to v2" }),
            None,
        )
        .await
        .unwrap();
    let rev2 = committed["commitOid"].as_str().unwrap().to_string();
    assert_ne!(rev1, rev2);

    // Commit-to-commit Diff -> standard RenderIr::DiffView with +n/-n stats and zero worktree pollution.
    let diff_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "diff",
            scope.clone(),
            EnvTier::Local,
            json!({ "leftRev": rev1, "rightRev": rev2, "path": "app.rs", "mode": "split" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(diff_res["stats"]["totalAdded"], 2);
    assert_eq!(diff_res["stats"]["totalDeleted"], 1);
    let diff_ir: RenderIr = serde_json::from_value(diff_res["diffView"].clone()).unwrap();
    match diff_ir {
        RenderIr::DiffView { hunks, .. } => assert!(!hunks.is_empty()),
        other => panic!("expected DiffView, got {other:?}"),
    }

    // Cross-commit read-only extraction (`git show`) must leave working tree 100% clean.
    let extracted = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "extract_rev",
            scope.clone(),
            EnvTier::Local,
            json!({ "rev": rev1, "path": "app.rs" }),
            None,
        )
        .await
        .unwrap();
    let staged_tmp = extracted["stagedTempPath"].as_str().unwrap();
    assert!(std::fs::read_to_string(staged_tmp).unwrap().contains("v1"));
    assert!(git_cmd(&repo, &["status", "--porcelain"]).trim().is_empty());

    // First-class Worktree lifecycle linked with kernel P3 Worktree Hub.
    let wt_dir = tmp.path().join("demo-wt-feat");
    let created_wt = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "worktree_create",
            scope.clone(),
            EnvTier::Local,
            json!({
                "branch": "feat/agent-isolation",
                "path": wt_dir.to_string_lossy(),
                "createBranch": true
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(created_wt["ok"], true);
    assert!(created_wt["hubWorktree"]["id"].is_string());

    let wt_list = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "worktree_list",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(wt_list["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(wt_list["hubWorktrees"].as_array().unwrap().len(), 1);

    // TopologyGraph includes commits, branches, AND worktrees!
    let topo_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "topology",
            scope.clone(),
            EnvTier::Local,
            json!({ "limit": 20 }),
            None,
        )
        .await
        .unwrap();
    let topo_ir: RenderIr = serde_json::from_value(topo_res["topology"].clone()).unwrap();
    match topo_ir {
        RenderIr::TopologyGraph { nodes, edges, .. } => {
            assert!(nodes.iter().any(|n| n.kind == "head-commit"));
            assert!(nodes.iter().any(|n| n.kind == "branch"));
            assert!(nodes.iter().any(|n| n.kind == "worktree"));
            assert!(!edges.is_empty());
        }
        other => panic!("expected TopologyGraph, got {other:?}"),
    }

    // Destructive `worktree_remove` MUST require approval under SafetyGate!
    let apr_err = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "worktree_remove",
            scope.clone(),
            EnvTier::Local,
            json!({ "path": wt_dir.to_string_lossy() }),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        apr_err.code,
        kova_protocol::rpc::RpcErrorCode::ApprovalRequired
    );
    let apr_id = apr_err.data.unwrap()["approvalId"]
        .as_str()
        .unwrap()
        .to_string();
    kernel
        .security
        .gate
        .decide_approval(ClientKind::DesktopTrusted, &apr_id, true)
        .unwrap();
    let removed = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "worktree_remove",
            scope.clone(),
            EnvTier::Local,
            json!({ "path": wt_dir.to_string_lossy() }),
            Some(&apr_id),
        )
        .await
        .unwrap();
    assert_eq!(removed["ok"], true);
    assert_eq!(removed["hubRemoved"], true);

    let pruned = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "worktree_prune",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(pruned["ok"], true);

    // Health check: simulate Detached HEAD + merge conflict check.
    git_cmd(&repo, &["checkout", "--detach", &rev1]);
    let health = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "health_check",
            scope.clone(),
            EnvTier::Local,
            json!({}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(health["detachedHead"], true);
    assert_eq!(health["healthy"], false);

    kernel.shutdown().await;
}

#[tokio::test]
async fn kova_db_sqlite_full_lifecycle_tx_pagination_export_and_security_negative_gates() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let db_path = tmp.path().join("app.sqlite");

    // Dynamically seed SQLite database inside tempfile::tempdir() (zero binary fixtures in repo).
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE customers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                email TEXT UNIQUE NOT NULL
            );
            CREATE TABLE orders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                customer_id INTEGER NOT NULL REFERENCES customers(id),
                amount REAL NOT NULL,
                status TEXT NOT NULL DEFAULT 'open'
            );
            CREATE INDEX idx_orders_customer ON orders(customer_id);
            INSERT INTO customers (name, email) VALUES ('Alice', 'alice@example.com'), ('Bob', 'bob@example.com');
            INSERT INTO orders (customer_id, amount, status) VALUES
                (1, 10.5, 'paid'),
                (1, 20.0, 'open'),
                (2, 35.75, 'paid'),
                (2, 42.0, 'shipped'),
                (1, 99.9, 'open');
            "#,
        )
        .unwrap();
    }

    let kernel = KovaKernel::boot(KernelConfig {
        kova_home: kova_home.clone(),
        extra_module_dirs: vec![repo_modules_dir()],
    })
    .await
    .unwrap();

    // 1. Add local SQLite connection and run `connection.test`.
    let local_conn = kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::CONNECTION_ADD,
            json!({
                "id": "sqlite-local",
                "name": "Local SQLite",
                "driver": "sqlite",
                "envTier": "local",
                "config": { "path": db_path.to_string_lossy() }
            }),
        )
        .await
        .unwrap();
    assert_eq!(local_conn["id"], "sqlite-local");

    let test_res = kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::CONNECTION_TEST,
            json!({ "id": "sqlite-local" }),
        )
        .await
        .unwrap();
    assert_eq!(test_res["healthy"], true, "test_res={test_res}");
    assert!(test_res["details"]["serverVersion"]
        .as_str()
        .unwrap()
        .contains("SQLite"));

    // 2. Open ReadWrite session on Local SQLite -> Schema tree (DB -> Tables -> Columns/Indexes/FKs).
    let sess = kernel
        .session
        .query
        .open(
            ClientKind::DesktopTrusted,
            "sqlite-local",
            kova_protocol::session::QuerySessionMode::ReadWrite,
        )
        .unwrap();

    let dbs = kernel
        .session
        .query
        .schema_tree(&sess.session_id, None, kernel.host.as_ref())
        .await
        .unwrap();
    assert!(dbs.iter().any(|n| n.id == "db:main"));

    let tables = kernel
        .session
        .query
        .schema_tree(&sess.session_id, Some("db:main"), kernel.host.as_ref())
        .await
        .unwrap();
    assert!(tables
        .iter()
        .any(|n| n.name == "orders" && n.kind == "table"));
    assert!(tables
        .iter()
        .any(|n| n.name == "customers" && n.kind == "table"));

    let order_children = kernel
        .session
        .query
        .schema_tree(
            &sess.session_id,
            Some("table:main:orders"),
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert!(order_children
        .iter()
        .any(|n| n.kind == "column" && n.name == "amount"));
    assert!(order_children
        .iter()
        .any(|n| n.kind == "index" && n.name == "idx_orders_customer"));
    assert!(order_children.iter().any(|n| n.kind == "foreignKey"));

    // 3. SELECT pagination (`max_rows = 2` across 5 rows -> 3 pages!).
    let exec = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "SELECT id, amount, status FROM orders ORDER BY id".into(),
                params: Vec::new(),
                opts: kova_protocol::session::QueryExecOpts {
                    max_rows: Some(2),
                    timeout_ms: Some(10_000),
                    read_only_guard: true,
                },
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    let p1 = exec.initial_page.unwrap();
    assert_eq!(p1.rows.len(), 2);
    assert_eq!(p1.next_cursor.as_deref(), Some("2"));
    assert_eq!(p1.total_hint, Some(5));

    let p2 = kernel
        .session
        .query
        .fetch_page(
            &exec.execution_id,
            p1.next_cursor.as_deref(),
            2,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(p2.rows.len(), 2);
    assert_eq!(p2.next_cursor.as_deref(), Some("4"));

    let p3 = kernel
        .session
        .query
        .fetch_page(
            &exec.execution_id,
            p2.next_cursor.as_deref(),
            2,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(p3.rows.len(), 1);
    assert_eq!(p3.next_cursor, None);

    // 4. EXPLAIN -> RenderIr::DataTable.
    let explain_ir = kernel
        .session
        .query
        .explain(
            &sess.session_id,
            "SELECT * FROM orders WHERE customer_id = 1",
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    match explain_ir {
        RenderIr::DataTable { page, .. } => {
            assert!(!page.rows.is_empty());
        }
        other => panic!("expected DataTable for SQLite EXPLAIN, got {other:?}"),
    }

    // 5. Explicit transaction ROLLBACK then COMMIT!
    kernel
        .session
        .query
        .tx(
            ClientKind::DesktopTrusted,
            &sess.session_id,
            kova_protocol::session::TxOp::Begin,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "INSERT INTO customers (name, email) VALUES ('Temp', 'temp@example.com')"
                    .into(),
                params: Vec::new(),
                opts: kova_protocol::session::QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    kernel
        .session
        .query
        .tx(
            ClientKind::DesktopTrusted,
            &sess.session_id,
            kova_protocol::session::TxOp::Rollback,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();

    let count_after_rb = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "SELECT COUNT(*) FROM customers".into(),
                params: Vec::new(),
                opts: Default::default(),
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(count_after_rb.initial_page.unwrap().rows[0][0], json!(2));

    kernel
        .session
        .query
        .tx(
            ClientKind::DesktopTrusted,
            &sess.session_id,
            kova_protocol::session::TxOp::Begin,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement:
                    "INSERT INTO customers (name, email) VALUES ('Carol', 'carol@example.com')"
                        .into(),
                params: Vec::new(),
                opts: kova_protocol::session::QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    kernel
        .session
        .query
        .tx(
            ClientKind::DesktopTrusted,
            &sess.session_id,
            kova_protocol::session::TxOp::Commit,
            kernel.host.as_ref(),
        )
        .await
        .unwrap();

    let count_after_commit = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "SELECT COUNT(*) FROM customers".into(),
                params: Vec::new(),
                opts: Default::default(),
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        count_after_commit.initial_page.unwrap().rows[0][0],
        json!(3)
    );

    // 6. Export Artifact (CSV, JSON, Markdown).
    for fmt in [
        kova_protocol::session::ExportFormat::Csv,
        kova_protocol::session::ExportFormat::Json,
        kova_protocol::session::ExportFormat::Markdown,
    ] {
        let art = kernel
            .session
            .query
            .export_artifact(&exec.execution_id, fmt, None)
            .unwrap();
        assert!(std::path::Path::new(&art.path).is_file());
        assert!(kernel.hub.artifacts.get(&art.id).unwrap().is_some());
    }

    // 7. Destructive SQL without WHERE (`UPDATE orders SET amount = 0`) MUST require approval even on Local!
    let no_where_err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: sess.session_id.clone(),
                statement: "UPDATE orders SET amount = 0".into(),
                params: Vec::new(),
                opts: kova_protocol::session::QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        no_where_err.code,
        kova_protocol::rpc::RpcErrorCode::ApprovalRequired
    );

    // 8. Negative Security Tests: Staging & Prod read-only lock, McpAgent strictly read-only, zero password leaks!
    let secret_pw = "DB_SECRET_NEVER_LEAK_778899";
    kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::SECRET_SET,
            json!({ "key": "prod_db_pw", "value": secret_pw }),
        )
        .await
        .unwrap();

    // Add Staging & Prod connections referencing Vault secret.
    kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::CONNECTION_ADD,
            json!({
                "id": "sqlite-staging",
                "name": "Staging SQLite",
                "driver": "sqlite",
                "envTier": "staging",
                "config": { "path": db_path.to_string_lossy() }
            }),
        )
        .await
        .unwrap();
    kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::CONNECTION_ADD,
            json!({
                "id": "pg-prod",
                "name": "Prod Postgres",
                "driver": "postgres",
                "envTier": "prod",
                "config": {
                    "host": "127.0.0.1",
                    "port": 1,
                    "username": "produser",
                    "password": "${secret:prod_db_pw}",
                    "database": "prod"
                },
                "secretRefs": ["prod_db_pw"]
            }),
        )
        .await
        .unwrap();

    // Staging rejects write SQL by default (`ReadOnlyLocked`).
    let stg_sess = kernel
        .session
        .query
        .open(
            ClientKind::DesktopTrusted,
            "sqlite-staging",
            kova_protocol::session::QuerySessionMode::ReadWrite,
        )
        .unwrap();
    let stg_err = kernel
        .session
        .query
        .execute(
            ClientKind::DesktopTrusted,
            kova_protocol::session::QueryExecReq {
                session_id: stg_sess.session_id.clone(),
                statement: "INSERT INTO customers (name, email) VALUES ('Bad', 'bad@example.com')"
                    .into(),
                params: Vec::new(),
                opts: kova_protocol::session::QueryExecOpts {
                    read_only_guard: false,
                    ..Default::default()
                },
                approval_id: None,
            },
            kernel.host.as_ref(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        stg_err.code,
        kova_protocol::rpc::RpcErrorCode::ReadOnlyLocked
    );

    // McpAgent read-only dynamic MCP tool succeeds on SELECT and STRICTLY refuses Mutate/Destructive!
    let (mcp_ro, _) = kernel
        .host
        .call_dynamic_mcp_tool(
            ClientKind::McpAgent,
            "kova_db__db_query_readonly",
            ExecutionScope::global(),
            json!({ "connectionId": "sqlite-local", "statement": "SELECT name FROM customers ORDER BY id" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(mcp_ro["initialPage"]["rows"].as_array().unwrap().len(), 3);

    let mcp_write_err = kernel
        .host
        .call_dynamic_mcp_tool(
            ClientKind::McpAgent,
            "kova_db__db_query_readonly",
            ExecutionScope::global(),
            json!({ "connectionId": "sqlite-local", "statement": "DELETE FROM customers WHERE id = 1" }),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        mcp_write_err.code,
        kova_protocol::rpc::RpcErrorCode::Unauthorized
    );

    // McpAgent refused reading unauthorized Prod connection!
    let mcp_prod_err = kernel
        .host
        .call_dynamic_mcp_tool(
            ClientKind::McpAgent,
            "kova_db__db_schema_inspect",
            ExecutionScope::global(),
            json!({ "connectionId": "pg-prod" }),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        mcp_prod_err.code,
        kova_protocol::rpc::RpcErrorCode::Unauthorized
    );

    // Trigger a failing Postgres test connection with Vault secret and verify password NEVER leaks!
    let pg_test = kernel
        .dispatch_rpc(
            ClientKind::DesktopTrusted,
            kova_protocol::methods::CONNECTION_TEST,
            json!({ "id": "pg-prod" }),
        )
        .await
        .unwrap();
    assert_eq!(pg_test["healthy"], false);
    assert!(!pg_test.to_string().contains(secret_pw));

    let audit_str = serde_json::to_string(&kernel.security.audit.list(50).unwrap()).unwrap();
    assert!(!audit_str.contains(secret_pw));
    let logs_str =
        serde_json::to_string(&kernel.telemetry.log_ring.tail(None, None, 100, true)).unwrap();
    assert!(!logs_str.contains(secret_pw));

    // Verify autocomplete schema symbols & table DDL tasks.
    let syms = kernel
        .host
        .run_task(
            ClientKind::DesktopTrusted,
            "kova-db",
            "schema_symbols",
            ExecutionScope::global(),
            EnvTier::Local,
            json!({ "connectionId": "sqlite-local" }),
            None,
        )
        .await
        .unwrap();
    assert!(syms["tables"]
        .as_array()
        .unwrap()
        .contains(&json!("orders")));
    assert!(syms["columnsByTable"]["orders"]
        .as_array()
        .unwrap()
        .contains(&json!("amount")));

    let ddl = kernel
        .host
        .run_task(
            ClientKind::DesktopTrusted,
            "kova-db",
            "table_ddl",
            ExecutionScope::global(),
            EnvTier::Local,
            json!({ "connectionId": "sqlite-local", "table": "orders" }),
            None,
        )
        .await
        .unwrap();
    assert!(ddl["ddl"].as_str().unwrap().contains("CREATE TABLE orders"));

    kernel.shutdown().await;
}

#[tokio::test]
async fn kova_docs_and_git_zero_pollution_polymorphic_diff_safe_html_bridge_and_batch_convert() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let repo = tmp.path().join("docs-repo");
    std::fs::create_dir_all(&repo).unwrap();

    git_cmd(&repo, &["init", "-b", "main"]);
    git_cmd(&repo, &["config", "user.name", "Kova Test"]);
    git_cmd(&repo, &["config", "user.email", "kova@example.com"]);

    let openapi_v1 = json!({
        "openapi": "3.0.3",
        "info": { "title": "Billing API", "version": "1.0.0", "description": "Initial release" },
        "paths": {
            "/invoices": {
                "get": { "summary": "List invoices", "responses": { "200": { "description": "OK" } } }
            }
        }
    });
    std::fs::write(
        repo.join("openapi.json"),
        serde_json::to_string_pretty(&openapi_v1).unwrap(),
    )
    .unwrap();
    std::fs::write(
        repo.join("config.json"),
        serde_json::to_string_pretty(&json!({ "env": "dev", "replicas": 1 })).unwrap(),
    )
    .unwrap();
    std::fs::write(
        repo.join("README.md"),
        "# Billing Service\n\n## Overview\n\nHello.\n",
    )
    .unwrap();

    let kernel = KovaKernel::boot(KernelConfig {
        kova_home,
        extra_module_dirs: vec![repo_modules_dir()],
    })
    .await
    .unwrap();

    let ws = kernel
        .hub
        .workspaces
        .open_workspace(&repo, Vec::new())
        .unwrap();
    let scope = ExecutionScope::Project {
        project_id: ws.id.clone(),
    };

    // 1. Transpile OpenAPI -> DOCX, MD, and standalone HTML report + verify P3 Artifact registration!
    let docx_res = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-docs",
            "transpile",
            scope.clone(),
            EnvTier::Local,
            json!({
                "inputPath": "openapi.json",
                "outputPath": "billing-spec.docx",
                "targetFormat": "docx",
                "overwrite": false
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(docx_res["ok"], true);
    assert_eq!(docx_res["registeredArtifacts"].as_array().unwrap().len(), 1);

    // Overwrite guard MUST reject overwriting existing `billing-spec.docx` when overwrite=false!
    let conflict = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-docs",
            "transpile",
            scope.clone(),
            EnvTier::Local,
            json!({
                "inputPath": "openapi.json",
                "outputPath": "billing-spec.docx",
                "targetFormat": "docx",
                "overwrite": false
            }),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code, kova_protocol::rpc::RpcErrorCode::Conflict);

    // Batch conversion pipeline (OpenAPI -> HTML + Markdown).
    let batch = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-docs",
            "batch_convert",
            scope.clone(),
            EnvTier::Local,
            json!({
                "items": [
                    { "inputPath": "openapi.json", "outputPath": "report.html", "targetFormat": "html", "overwrite": false },
                    { "inputPath": "openapi.json", "outputPath": "report.md", "targetFormat": "md", "overwrite": false }
                ]
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(batch["succeeded"], 2);
    assert_eq!(batch["failed"], 0);
    assert_eq!(batch["registeredArtifacts"].as_array().unwrap().len(), 2);

    // 2. Preview generated `.docx`, `.md`, `.json`, and `.html` (verifying real HTTP GET on 127.0.0.1 SafeHtml bridge!).
    let docx_ir = kernel
        .host
        .preview(scope.clone(), "billing-spec.docx", None)
        .await
        .unwrap();
    match docx_ir {
        RenderIr::Markdown { content, .. } => {
            assert!(content.contains("Billing API (v1.0.0)"));
            assert!(content.contains("/invoices"));
        }
        other => panic!("expected Markdown IR for DOCX preview, got {other:?}"),
    }

    let md_ir = kernel
        .host
        .preview(scope.clone(), "README.md", None)
        .await
        .unwrap();
    match md_ir {
        RenderIr::Markdown { toc, .. } => assert_eq!(toc.len(), 2),
        other => panic!("expected Markdown IR, got {other:?}"),
    }

    let html_ir = kernel
        .host
        .preview(scope.clone(), "report.html", None)
        .await
        .unwrap();
    match html_ir {
        RenderIr::SafeHtml {
            preview_url, mime, ..
        } => {
            assert!(
                preview_url.starts_with("http://127.0.0.1:"),
                "url={preview_url}"
            );
            assert!(preview_url.contains("token="), "url={preview_url}");
            assert!(mime.contains("text/html"));

            // Perform real loopback HTTP GET against PreviewBridge to verify 200 OK + CSP sandbox!
            let rest = preview_url.strip_prefix("http://").unwrap();
            let (host_port, req_target) = rest.split_once('/').unwrap();
            let mut stream = tokio::net::TcpStream::connect(host_port).await.unwrap();
            let req = format!(
                "GET /{req_target} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"
            );
            tokio::io::AsyncWriteExt::write_all(&mut stream, req.as_bytes())
                .await
                .unwrap();
            let mut resp = Vec::new();
            tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut resp)
                .await
                .unwrap();
            let resp_text = String::from_utf8_lossy(&resp);
            assert!(resp_text.starts_with("HTTP/1.1 200 OK"), "resp={resp_text}");
            assert!(resp_text.contains("Content-Security-Policy: sandbox"));
            assert!(resp_text.contains("Billing API (v1.0.0)"));
        }
        other => panic!("expected SafeHtml IR for HTML preview, got {other:?}"),
    }

    // 3. Commit v1 of `billing-spec.docx` and `config.json`, then generate v2 & commit v2.
    git_cmd(
        &repo,
        &["add", "openapi.json", "billing-spec.docx", "config.json"],
    );
    git_cmd(&repo, &["commit", "-m", "v1 docs and config"]);
    let rev1 = git_cmd(&repo, &["rev-parse", "HEAD"]).trim().to_string();

    let openapi_v2 = json!({
        "openapi": "3.0.3",
        "info": { "title": "Billing API", "version": "2.0.0", "description": "Added refunds endpoint" },
        "paths": {
            "/invoices": {
                "get": { "summary": "List invoices", "responses": { "200": { "description": "OK" } } }
            },
            "/refunds": {
                "post": { "summary": "Issue refund", "responses": { "201": { "description": "Created" } } }
            }
        }
    });
    std::fs::write(
        repo.join("openapi.json"),
        serde_json::to_string_pretty(&openapi_v2).unwrap(),
    )
    .unwrap();
    std::fs::write(
        repo.join("config.json"),
        serde_json::to_string_pretty(&json!({ "env": "prod", "replicas": 3, "tls": true }))
            .unwrap(),
    )
    .unwrap();
    kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-docs",
            "transpile",
            scope.clone(),
            EnvTier::Local,
            json!({
                "inputPath": "openapi.json",
                "outputPath": "billing-spec.docx",
                "targetFormat": "docx",
                "overwrite": true
            }),
            None,
        )
        .await
        .unwrap();
    git_cmd(
        &repo,
        &["add", "openapi.json", "billing-spec.docx", "config.json"],
    );
    git_cmd(&repo, &["commit", "-m", "v2 docs and config"]);
    let rev2 = git_cmd(&repo, &["rev-parse", "HEAD"]).trim().to_string();

    // 4. Zero-coupling collaboration: call `kova-git:diff` on `billing-spec.docx` & `config.json` across Git commits!
    // `kova-git` extracts bytes via `git show` into isolated staging and delegates to `kova-docs` via kernel `differs`!
    let docx_git_diff = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "diff",
            scope.clone(),
            EnvTier::Local,
            json!({ "leftRev": rev1, "rightRev": rev2, "path": "billing-spec.docx" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(docx_git_diff["delegated"], true);
    let docx_diff_ir: RenderIr = serde_json::from_value(docx_git_diff["diffView"].clone()).unwrap();
    match docx_diff_ir {
        RenderIr::DiffView {
            structured_changes,
            hunks,
            ..
        } => {
            assert!(
                !structured_changes.is_empty(),
                "expected DOCX paragraph/table diff changes"
            );
            assert!(!hunks.is_empty());
        }
        other => panic!("expected DiffView IR for DOCX git diff, got {other:?}"),
    }

    let json_git_diff = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-git",
            "diff",
            scope.clone(),
            EnvTier::Local,
            json!({ "leftRev": rev1, "rightRev": rev2, "path": "config.json" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(json_git_diff["delegated"], true);
    let json_diff_ir: RenderIr = serde_json::from_value(json_git_diff["diffView"].clone()).unwrap();
    match json_diff_ir {
        RenderIr::DiffView {
            structured_changes, ..
        } => {
            assert!(structured_changes
                .iter()
                .any(|c| c.path == "$.replicas" && c.change == "modified"));
            assert!(structured_changes
                .iter()
                .any(|c| c.path == "$.tls" && c.change == "added"));
        }
        other => panic!("expected DiffView IR for JSON git diff, got {other:?}"),
    }

    // Confirm ZERO worktree pollution on tracked files!
    let tracked_dirty = git_cmd(&repo, &["status", "--porcelain", "-uno"]);
    assert!(
        tracked_dirty.trim().is_empty(),
        "Git diff must never dirty tracked worktree: {tracked_dirty}"
    );

    // 5. OS-aware document toolchain probe returns R1 remediation for missing tools.
    let probe = kernel
        .host
        .run_task(
            ClientKind::CliInteractive,
            "kova-docs",
            "probe_toolchains",
            scope.clone(),
            EnvTier::Local,
            json!({ "tools": ["pandoc", "typst", "soffice", "qpdf", "nonexistent_doc_tool_xyz"] }),
            None,
        )
        .await
        .unwrap();
    let missing = probe["toolchains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tool"] == "nonexistent_doc_tool_xyz")
        .unwrap();
    assert_eq!(missing["available"], false);
    assert_eq!(missing["installRemediation"]["tier"], "r1");

    kernel.shutdown().await;
}
