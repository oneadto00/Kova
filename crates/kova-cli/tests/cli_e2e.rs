use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn find_kovad_bin() -> PathBuf {
    let cli_bin = PathBuf::from(env!("CARGO_BIN_EXE_kova"));
    let dir = cli_bin.parent().unwrap();
    let name = if cfg!(windows) { "kovad.exe" } else { "kovad" };
    dir.join(name)
}

fn run_cli(home: &std::path::Path, kovad: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kova"))
        .env("KOVA_VAULT_BACKEND", "file")
        .arg("--json")
        .arg("--home")
        .arg(home)
        .arg("--daemon-bin")
        .arg(kovad)
        .args(args)
        .output()
        .expect("run kova cli")
}

#[test]
fn cli_end_to_end_daemon_workspace_secrets_connections_and_exit_codes() {
    let kovad = find_kovad_bin();
    assert!(
        kovad.is_file(),
        "kovad binary must exist at {} (run cargo build --workspace)",
        kovad.display()
    );

    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");
    let proj_dir = tmp.path().join("sample-proj");
    std::fs::create_dir_all(&proj_dir).unwrap();

    // 1. Auto-start daemon via CLI `daemon start`.
    let out = run_cli(&kova_home, &kovad, &["daemon", "start"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["started"], true);

    // 2. `workspace open` + `workspace list`.
    let out = run_cli(
        &kova_home,
        &kovad,
        &["workspace", "open", proj_dir.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0));

    let out = run_cli(&kova_home, &kovad, &["workspace", "list"]);
    assert_eq!(out.status.code(), Some(0));
    let list: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(list["workspaces"].as_array().unwrap().len(), 1);

    // 3. `secret set` & `secret list` (never prints secret value).
    let secret_val = "CLI_SECRET_XYZ_98765";
    let out = run_cli(
        &kova_home,
        &kovad,
        &["secret", "set", "api_key", "--value", secret_val],
    );
    assert_eq!(out.status.code(), Some(0));
    let out = run_cli(&kova_home, &kovad, &["secret", "list"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout_str = String::from_utf8_lossy(&out.stdout);
    assert!(stdout_str.contains("api_key"));
    assert!(!stdout_str.contains(secret_val));

    // 4. Add Prod connection and verify write query returns unified exit code 3 (ReadOnlyLocked).
    let out = run_cli(
        &kova_home,
        &kovad,
        &[
            "connection",
            "add",
            "--id",
            "prod-pg",
            "--name",
            "Prod PG",
            "--driver",
            "stub-driver",
            "--env",
            "prod",
        ],
    );
    assert_eq!(out.status.code(), Some(0));

    let out = run_cli(
        &kova_home,
        &kovad,
        &["db", "query", "prod-pg", "UPDATE accounts SET balance = 0"],
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "Prod mutation must exit with unified code 3 (ReadOnlyLocked/ApprovalRequired), got {:?}, stdout={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout)
    );

    // 5. Invalid `run` target format returns unified exit code 2 (InvalidParams).
    let out = run_cli(&kova_home, &kovad, &["run", "missing_colon_target"]);
    assert_eq!(out.status.code(), Some(2));

    // 6. `doctor` & `audit list`.
    let out = run_cli(&kova_home, &kovad, &["doctor"]);
    assert_eq!(out.status.code(), Some(0));
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(doc["toolchains"].as_array().is_some());

    let out = run_cli(&kova_home, &kovad, &["audit", "list", "--limit", "10"]);
    assert_eq!(out.status.code(), Some(0));
    let audit_str = String::from_utf8_lossy(&out.stdout);
    assert!(!audit_str.contains(secret_val));

    // 7. Stop daemon cleanly.
    let out = run_cli(&kova_home, &kovad, &["daemon", "stop"]);
    assert_eq!(out.status.code(), Some(0));
}
