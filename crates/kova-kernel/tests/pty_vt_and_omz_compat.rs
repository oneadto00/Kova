use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::scope::ExecutionScope;
use kova_protocol::session::PtyCreateReq;

#[tokio::test]
async fn pty_read_write_resize_and_vt_grid_snapshot_consistency() {
    let tmp = tempfile::tempdir().unwrap();
    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let info = kernel
        .session
        .pty
        .create(PtyCreateReq {
            scope: ExecutionScope::global(),
            title: Some("VT Test".into()),
            shell: Some("/bin/sh".into()),
            args: Vec::new(),
            cwd: Some(tmp.path().to_string_lossy().into_owned()),
            env: BTreeMap::new(),
            cols: 80,
            rows: 24,
            raw_pty: true,
        })
        .unwrap();

    kernel
        .session
        .pty
        .write(&info.session_id, b"echo VT_GRID_TOKEN_777\n")
        .unwrap();

    let mut found = false;
    for _ in 0..40 {
        let snap = kernel.session.pty.snapshot(&info.session_id).unwrap();
        if snap.lines.iter().any(|l| l.contains("VT_GRID_TOKEN_777")) {
            assert_eq!(snap.cols, 80);
            assert_eq!(snap.rows, 24);
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(found, "VT grid snapshot must contain written token");

    let resized = kernel
        .session
        .pty
        .resize(&info.session_id, 110, 32)
        .unwrap();
    assert_eq!(resized.cols, 110);
    assert_eq!(resized.rows, 32);

    let snap_after = kernel.session.pty.snapshot(&info.session_id).unwrap();
    assert_eq!(snap_after.cols, 110);
    assert_eq!(snap_after.rows, 32);
    assert_eq!(snap_after.lines.len(), 32);

    kernel.session.pty.close(&info.session_id).unwrap();
    kernel.shutdown().await;
}

#[tokio::test]
async fn zsh_zdotdir_bootstrap_zero_init_pollution_untouched_zshrc_and_osc133_blocks() {
    if !Path::new("/bin/zsh").exists() {
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let fake_home = tmp.path().join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();

    // Simulated user .zshrc asserting ZDOTDIR was restored and p10k integration flag is set
    // without emitting any init noise and preserving user PROMPT.
    let sentinel_file = tmp.path().join("init_check.txt");
    let zshrc_path = fake_home.join(".zshrc");
    let zshrc_content = format!(
        "PROMPT='MY_P10K_THEME> '\n\
         printf 'ZDOTDIR=%s|P9K=%s\\n' \"${{ZDOTDIR:-UNSET}}\" \"${{POWERLEVEL9K_TERM_SHELL_INTEGRATION:-UNSET}}\" > '{}'\n",
        sentinel_file.display()
    );
    std::fs::write(&zshrc_path, &zshrc_content).unwrap();
    let orig_mtime = std::fs::metadata(&zshrc_path).unwrap().modified().unwrap();

    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let mut env = BTreeMap::new();
    env.insert("HOME".into(), fake_home.to_string_lossy().into_owned());

    let pty = kernel
        .session
        .pty
        .create(PtyCreateReq {
            scope: ExecutionScope::global(),
            title: Some("OMZ Zsh Test".into()),
            shell: Some("/bin/zsh".into()),
            args: Vec::new(),
            cwd: Some(fake_home.to_string_lossy().into_owned()),
            env,
            cols: 100,
            rows: 24,
            raw_pty: false,
        })
        .unwrap();

    // Wait for zsh to finish sourcing .zshrc and render its untouched custom prompt.
    let mut prompt_ready = false;
    for _ in 0..60 {
        let snap = kernel.session.pty.snapshot(&pty.session_id).unwrap();
        let joined = snap.lines.join("\n");
        if joined.contains("MY_P10K_THEME>") {
            // Ensure zero bootstrap noise / error lines appeared before prompt.
            assert!(
                !joined.contains("command not found") && !joined.contains("parse error"),
                "unexpected zsh bootstrap output: {joined}"
            );
            prompt_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(prompt_ready, "zsh should preserve user PROMPT cleanly");

    // Verify ZDOTDIR was restored before sourcing user .zshrc and POWERLEVEL9K flag set.
    let init_check = std::fs::read_to_string(&sentinel_file).unwrap();
    assert_eq!(init_check.trim(), "ZDOTDIR=UNSET|P9K=true");

    // Verify user's original .zshrc was NEVER modified.
    assert_eq!(std::fs::read_to_string(&zshrc_path).unwrap(), zshrc_content);
    assert_eq!(
        std::fs::metadata(&zshrc_path).unwrap().modified().unwrap(),
        orig_mtime
    );

    // Run a succeeding command and a failing command to verify OSC 133 extraction.
    kernel
        .session
        .pty
        .write(&pty.session_id, b"echo KOVA_OSC_OK\n")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(350)).await;
    kernel
        .session
        .pty
        .write(&pty.session_id, b"sh -c 'echo KOVA_OSC_FAIL; exit 42'\n")
        .unwrap();

    let mut blocks = Vec::new();
    for _ in 0..40 {
        blocks = kernel
            .session
            .pty
            .recent_blocks(&pty.session_id, 10)
            .unwrap();
        if blocks.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(
        blocks.len() >= 2,
        "expected >= 2 OSC 133 command blocks, got {blocks:?}"
    );
    let ok_block = blocks
        .iter()
        .find(|b| b.exit_code == Some(0) && b.clean_output.contains("KOVA_OSC_OK"))
        .expect("missing succeeding OSC 133 block");
    assert!(ok_block.command.contains("KOVA_OSC_OK"));

    let fail_block = blocks
        .iter()
        .find(|b| b.exit_code == Some(42) && b.clean_output.contains("KOVA_OSC_FAIL"))
        .expect("missing failing OSC 133 block");
    assert_eq!(fail_block.exit_code, Some(42));

    // Non-zero PTY command must automatically enter the P4 Diagnostic Bus.
    let diags = kernel.telemetry.diagnostics.list(None, false);
    assert!(
        diags.iter().any(|d| d.summary.contains("42")),
        "expected diagnostic for exit code 42, got {diags:?}"
    );

    kernel.session.pty.close(&pty.session_id).unwrap();
    kernel.shutdown().await;
}
