use std::path::{Path, PathBuf};
use std::process::Command;

use kova_protocol::rpc::RpcError;
use kova_protocol::security::{RiskLevel, ToolchainStatus};
use kova_protocol::telemetry::{
    RemediationAction, RemediationPlan, RemediationTier, RemediationVerifyAction,
};

/// Default document conversion toolchains probed dynamically according to `std::env::consts::OS`.
pub fn default_doc_tools() -> Vec<&'static str> {
    let mut tools = vec!["pandoc", "typst", "soffice", "qpdf"];
    if std::env::consts::OS == "macos" {
        tools.push("textutil");
    }
    tools
}

/// Probes host document toolchains across PATH without invoking a shell and builds OS-specific R1 install guides.
pub fn probe_doc_toolchains(tools: &[&str]) -> Vec<ToolchainStatus> {
    tools.iter().map(|t| probe_tool(t)).collect()
}

pub fn probe_tool(tool: &str) -> ToolchainStatus {
    if let Some(path) = find_on_path(tool) {
        let version = probe_version(&path, tool);
        ToolchainStatus {
            tool: tool.to_string(),
            available: true,
            path: Some(path.to_string_lossy().into_owned()),
            version,
            portable_path: None,
            install_remediation: None,
        }
    } else {
        ToolchainStatus {
            tool: tool.to_string(),
            available: false,
            path: None,
            version: None,
            portable_path: None,
            install_remediation: Some(build_install_guide(tool)),
        }
    }
}

pub fn build_install_guide(tool: &str) -> RemediationPlan {
    let (exe, args, preview) = match std::env::consts::OS {
        "macos" => {
            let pkg = match tool {
                "soffice" => "libreoffice",
                other => other,
            };
            let is_cask = pkg == "libreoffice";
            let args = if is_cask {
                vec!["install".into(), "--cask".into(), pkg.into()]
            } else {
                vec!["install".into(), pkg.into()]
            };
            let preview = format!("brew {}", args.join(" "));
            ("brew".to_string(), args, preview)
        }
        "windows" => {
            let pkg = match tool {
                "soffice" => "TheDocumentFoundation.LibreOffice",
                "pandoc" => "JohnMacFarlane.Pandoc",
                "typst" => "Typst.Typst",
                other => other,
            };
            (
                "winget".to_string(),
                vec!["install".into(), pkg.into()],
                format!("winget install {pkg}"),
            )
        }
        _ => {
            let pkg = match tool {
                "soffice" => "libreoffice",
                other => other,
            };
            (
                "sudo".to_string(),
                vec!["apt-get".into(), "install".into(), "-y".into(), pkg.into()],
                format!("sudo apt-get install -y {pkg}"),
            )
        }
    };

    RemediationPlan {
        id: format!("rem-docs-install-{tool}"),
        tier: RemediationTier::R1,
        risk: RiskLevel::Mutate,
        title: format!("Install missing document toolchain `{tool}`"),
        description: format!(
            "Document tool `{tool}` was not found on {}. Install it to enable external conversion.",
            std::env::consts::OS
        ),
        preview_command: Some(preview),
        affected_resources: vec![format!("toolchain:{tool}")],
        action: RemediationAction::ExecCommand {
            exe,
            args,
            cwd: None,
        },
        verify_action: RemediationVerifyAction::RunCommand {
            exe: tool.to_string(),
            args: vec!["--version".to_string()],
            cwd: None,
        },
    }
}

/// Runs an external vectorized document converter (`typst`, `pandoc`, `soffice`, or macOS `textutil`).
pub fn convert_with_external_tool(
    input_path: &Path,
    output_path: &Path,
    target_format: &str,
    overwrite: bool,
) -> Result<(String, PathBuf), RpcError> {
    if output_path.exists() && !overwrite {
        return Err(RpcError::conflict(format!(
            "target file `{}` already exists; pass `overwrite: true` to replace it",
            output_path.display()
        )));
    }

    let in_ext = input_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let target = target_format.trim_start_matches('.').to_ascii_lowercase();

    // 1. Typst source -> PDF/HTML via `typst compile`
    if in_ext == "typ" {
        let st = probe_tool("typst");
        if !st.available {
            return Err(RpcError::not_found("missing host tool `typst`")
                .with_data(serde_json::to_value(st.install_remediation).unwrap()));
        }
        let exe = st.path.unwrap_or_else(|| "typst".to_string());
        run_vectorized_atomic(
            &exe,
            |tmp| {
                vec![
                    "compile".into(),
                    input_path.to_string_lossy().into_owned(),
                    tmp.to_string_lossy().into_owned(),
                ]
            },
            output_path,
            overwrite,
        )?;
        return Ok(("typst".to_string(), output_path.to_path_buf()));
    }

    // 2. Pandoc general markup/office conversion
    let pandoc_st = probe_tool("pandoc");
    if pandoc_st.available {
        let exe = pandoc_st.path.unwrap_or_else(|| "pandoc".to_string());
        run_vectorized_atomic(
            &exe,
            |tmp| {
                vec![
                    input_path.to_string_lossy().into_owned(),
                    "-o".into(),
                    tmp.to_string_lossy().into_owned(),
                ]
            },
            output_path,
            overwrite,
        )?;
        return Ok(("pandoc".to_string(), output_path.to_path_buf()));
    }

    // 3. macOS native `textutil` fallback (docx/rtf/html/txt)
    if std::env::consts::OS == "macos" && matches!(target.as_str(), "docx" | "html" | "txt" | "rtf")
    {
        let tu = probe_tool("textutil");
        if tu.available {
            let exe = tu.path.unwrap_or_else(|| "textutil".to_string());
            run_vectorized_atomic(
                &exe,
                |tmp| {
                    vec![
                        "-convert".into(),
                        target.clone(),
                        "-output".into(),
                        tmp.to_string_lossy().into_owned(),
                        input_path.to_string_lossy().into_owned(),
                    ]
                },
                output_path,
                overwrite,
            )?;
            return Ok(("textutil".to_string(), output_path.to_path_buf()));
        }
    }

    // 4. LibreOffice `soffice` fallback
    let soffice_st = probe_tool("soffice");
    if soffice_st.available {
        let exe = soffice_st.path.unwrap_or_else(|| "soffice".to_string());
        let parent = output_path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|e| RpcError::internal(format!("failed creating output dir: {e}")))?;
        let out = Command::new(&exe)
            .args([
                "--headless",
                "--convert-to",
                &target,
                "--outdir",
                &parent.to_string_lossy(),
                &input_path.to_string_lossy(),
            ])
            .output()
            .map_err(|e| RpcError::internal(format!("soffice failed: {e}")))?;
        if !out.status.success() {
            return Err(RpcError::internal(format!(
                "soffice exited with {:?}: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        return Ok(("soffice".to_string(), output_path.to_path_buf()));
    }

    // None available -> return actionable R1 installation guidance!
    let guide = build_install_guide("pandoc");
    Err(RpcError::not_found(format!(
        "no external converter (pandoc/soffice) available to convert `.{in_ext}` -> `.{target}`"
    ))
    .with_data(serde_json::json!({ "remediation": guide })))
}

fn run_vectorized_atomic<F>(
    exe: &str,
    build_args: F,
    output_path: &Path,
    overwrite: bool,
) -> Result<(), RpcError>
where
    F: FnOnce(&Path) -> Vec<String>,
{
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| RpcError::internal(format!("failed creating output dir: {e}")))?;

    let ext = output_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("tmp");
    let tmp_path = parent.join(format!(".kova-tmp-{}.{ext}", uuid::Uuid::new_v4().simple()));
    let args = build_args(&tmp_path);

    let out = Command::new(exe).args(&args).output().map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        RpcError::internal(format!("failed launching `{exe}`: {e}"))
    })?;

    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(RpcError::internal(format!(
            "`{exe}` exited with {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        )));
    }

    if output_path.exists() && !overwrite {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(RpcError::conflict(format!(
            "target file `{}` already exists; pass `overwrite: true` to replace it",
            output_path.display()
        )));
    }

    std::fs::rename(&tmp_path, output_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        RpcError::internal(format!("atomic rename failed: {e}"))
    })?;
    Ok(())
}

fn find_on_path(tool: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(env_path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&env_path));
    }
    #[cfg(target_os = "macos")]
    for std_dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let p = PathBuf::from(std_dir);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }

    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{tool}.exe"),
            format!("{tool}.cmd"),
            tool.to_string(),
        ]
    } else {
        vec![tool.to_string()]
    };

    for dir in dirs {
        for name in &names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn probe_version(path: &Path, tool: &str) -> Option<String> {
    let arg = if tool == "textutil" {
        "-help"
    } else {
        "--version"
    };
    let out = Command::new(path).arg(arg).output().ok()?;
    let text = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.chars().take(120).collect())
}
