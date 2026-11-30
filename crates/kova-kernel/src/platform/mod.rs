pub mod port;
pub mod process;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use kova_protocol::rpc::RpcError;

/// Current UTC wall-clock timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Current UTC wall-clock timestamp in seconds.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns `(os, arch)` metadata for diagnostics and toolchain guidance.
pub fn host_os_arch() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

/// Resolves the active `KOVA_HOME` directory (`KOVA_HOME` env override -> `~/.kova`).
pub fn resolve_kova_home(override_home: Option<&Path>) -> PathBuf {
    if let Some(p) = override_home {
        return p.to_path_buf();
    }
    if let Some(custom) = std::env::var_os("KOVA_HOME") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .map(|h| h.join(".kova"))
        .unwrap_or_else(|| std::env::temp_dir().join("kova-home"))
}

/// Ensures directory exists with restricted permissions (`0700` on Unix).
pub fn ensure_private_dir(dir: &Path) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Resolves user's default login shell without mutating any host config files.
pub fn detect_user_shell() -> String {
    #[cfg(unix)]
    {
        if let Ok(sh) = std::env::var("SHELL") {
            if !sh.trim().is_empty() && Path::new(&sh).exists() {
                return sh;
            }
        }
        if Path::new("/bin/zsh").exists() {
            return "/bin/zsh".to_string();
        }
        "/bin/sh".to_string()
    }
    #[cfg(windows)]
    {
        if let Ok(comspec) = std::env::var("COMSPEC") {
            if !comspec.trim().is_empty() {
                return comspec;
            }
        }
        "powershell.exe".to_string()
    }
}

/// Probes host search PATH including portable Kova runtimes (`$KOVA_HOME/runtimes/bin`)
/// and login shell PATH fallback.
pub fn collect_search_paths(kova_home: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let portable_bin = kova_home.join("runtimes").join("bin");
    if portable_bin.is_dir() {
        paths.push(portable_bin);
    }

    if let Some(env_path) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&env_path) {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }

    #[cfg(target_os = "macos")]
    for standard in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let p = PathBuf::from(standard);
        if p.is_dir() && !paths.contains(&p) {
            paths.push(p);
        }
    }

    paths
}

/// Finds an executable across `$KOVA_HOME/runtimes` and host PATH without invoking a shell.
pub fn find_executable(tool: &str, kova_home: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let portable_dir = kova_home.join("runtimes").join("bin");
    let portable_candidate = executable_candidate_in(&portable_dir, tool);
    if portable_candidate.is_some() {
        return (portable_candidate.clone(), portable_candidate);
    }

    for dir in collect_search_paths(kova_home) {
        if let Some(found) = executable_candidate_in(&dir, tool) {
            return (Some(found), None);
        }
    }
    (None, None)
}

fn executable_candidate_in(dir: &Path, tool: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let candidates = [
        format!("{tool}.exe"),
        format!("{tool}.cmd"),
        format!("{tool}.bat"),
        tool.to_string(),
    ];
    #[cfg(not(windows))]
    let candidates = [tool.to_string()];

    for name in candidates {
        let p = dir.join(name);
        if p.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&p) {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return Some(p);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                return Some(p);
            }
        }
    }
    None
}

/// Opens a file at an exact line/column in the user's preferred external IDE (strictly vectorized).
pub fn open_in_external_ide(
    file_path: &str,
    line: Option<u32>,
    col: Option<u32>,
    preferred_ide: Option<&str>,
) -> Result<String, RpcError> {
    let ide = preferred_ide
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("KOVA_IDE").ok())
        .or_else(|| std::env::var("VISUAL").ok())
        .or_else(|| std::env::var("EDITOR").ok());

    let location = match (line, col) {
        (Some(l), Some(c)) => format!("{file_path}:{l}:{c}"),
        (Some(l), None) => format!("{file_path}:{l}"),
        _ => file_path.to_string(),
    };

    if let Some(editor) = ide {
        let args = if editor.ends_with("code")
            || editor.ends_with("cursor")
            || editor.ends_with("windsurf")
            || editor.ends_with("zed")
        {
            vec!["--goto".to_string(), location.clone()]
        } else {
            vec![file_path.to_string()]
        };

        Command::new(&editor)
            .args(&args)
            .spawn()
            .map_err(|e| RpcError::internal(format!("failed to launch IDE `{editor}`: {e}")))?;
        return Ok(format!("{editor} {}", args.join(" ")));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(file_path)
            .spawn()
            .map_err(|e| RpcError::internal(format!("failed to launch macOS open: {e}")))?;
        Ok(format!("open {file_path}"))
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(file_path)
            .spawn()
            .map_err(|e| RpcError::internal(format!("failed to launch xdg-open: {e}")))?;
        Ok(format!("xdg-open {file_path}"))
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe")
            .arg(file_path)
            .spawn()
            .map_err(|e| RpcError::internal(format!("failed to launch explorer.exe: {e}")))?;
        Ok(format!("explorer.exe {file_path}"))
    }
}
