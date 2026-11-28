use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use crate::error::{KernelError, KernelResult};

/// Returns normalized OS name: "macos" | "windows" | "linux" (or std::env::consts::OS).
pub fn current_os() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        std::env::consts::OS
    }
}

/// Returns CPU architecture identifier (e.g. "aarch64", "x86_64").
pub fn current_arch() -> &'static str {
    std::env::consts::ARCH
}

/// Resolves the current user's home directory across Unix and Windows.
pub fn user_home_dir() -> KernelResult<PathBuf> {
    #[cfg(unix)]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return Ok(PathBuf::from(home));
            }
        }
        Err(KernelError::Internal(
            "HOME environment variable is not set".into(),
        ))
    }

    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return Ok(PathBuf::from(profile));
            }
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            let combined = format!("{drive}{path}");
            if !combined.trim().is_empty() {
                return Ok(PathBuf::from(combined));
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return Ok(PathBuf::from(local));
            }
        }
        Err(KernelError::Internal(
            "USERPROFILE / LOCALAPPDATA environment variable is not set".into(),
        ))
    }

    #[cfg(not(any(unix, windows)))]
    {
        std::env::current_dir().map_err(KernelError::Io)
    }
}

/// Resolves Kova's data home directory across macOS, Linux, and Windows.
/// Honors `KOVA_HOME` override when set.
pub fn default_home_dir() -> KernelResult<PathBuf> {
    if let Ok(custom) = std::env::var("KOVA_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    #[cfg(unix)]
    {
        Ok(user_home_dir()?.join(".kova"))
    }

    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return Ok(PathBuf::from(profile).join(".kova"));
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return Ok(PathBuf::from(local).join("Kova"));
            }
        }
        Err(KernelError::Internal(
            "Unable to determine Kova home directory on Windows".into(),
        ))
    }

    #[cfg(not(any(unix, windows)))]
    {
        Ok(user_home_dir()?.join(".kova"))
    }
}

/// Resolves the user's effective PATH once so GUI-launched Kova can always find
/// standard developer toolchains (Homebrew, Cargo, Node, Git, Python, Scoop, Chocolatey, etc.).
pub fn resolved_user_path() -> &'static str {
    static PATH_CELL: OnceLock<String> = OnceLock::new();
    PATH_CELL.get_or_init(build_resolved_user_path)
}

#[cfg(unix)]
fn build_resolved_user_path() -> String {
    use std::io::Read;
    use std::time::{Duration, Instant};

    let mut segments: Vec<String> = Vec::new();
    let mut push_unique = |raw: &str| {
        for part in raw.split(':') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !segments.iter().any(|s| s == trimmed) {
                segments.push(trimmed.to_string());
            }
        }
    };

    if let Ok(current) = std::env::var("PATH") {
        push_unique(&current);
    }

    // Probe login shell PATH with a strict 1500ms timeout
    #[cfg(target_os = "macos")]
    let default_shell = "/bin/zsh";
    #[cfg(not(target_os = "macos"))]
    let default_shell = "/bin/bash";

    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_shell.to_string());

    if let Ok(mut child) = Command::new(&shell)
        .args(["-lc", "printf '%s' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        let deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            match child.try_wait() {
                Ok(Some(st)) if st.success() => {
                    if let Some(mut out) = child.stdout.take() {
                        let mut buf = String::new();
                        let _ = out.read_to_string(&mut buf);
                        push_unique(&buf);
                    }
                    break;
                }
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        push_unique(&format!("{home}/.cargo/bin"));
        push_unique(&format!("{home}/.local/bin"));
    }

    #[cfg(target_os = "macos")]
    push_unique("/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");

    #[cfg(not(target_os = "macos"))]
    push_unique("/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:/snap/bin");

    segments.join(":")
}

#[cfg(windows)]
fn build_resolved_user_path() -> String {
    let mut segments: Vec<String> = Vec::new();
    let mut push_unique = |raw: &str| {
        for part in raw.split(';') {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !segments
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(trimmed))
            {
                segments.push(trimmed.to_string());
            }
        }
    };

    if let Ok(current) = std::env::var("PATH") {
        push_unique(&current);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        push_unique(&format!(r"{profile}\.cargo\bin"));
        push_unique(&format!(r"{profile}\scoop\shims"));
        push_unique(&format!(r"{profile}\.local\bin"));
    }
    push_unique(r"C:\ProgramData\chocolatey\bin");
    segments.join(";")
}

#[cfg(not(any(unix, windows)))]
fn build_resolved_user_path() -> String {
    std::env::var("PATH").unwrap_or_default()
}

/// Locates an executable in `resolved_user_path()`.
pub fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let candidates: Vec<String> = if cfg!(windows) && !name.contains('.') {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    };

    for dir in resolved_user_path().split(sep) {
        let dir_path = Path::new(dir);
        for cand in &candidates {
            let full = dir_path.join(cand);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

// ============================================================================
// Cross-Platform Process Tree Management
// ============================================================================

/// Configures a `Command` before spawning so its process tree can be cleanly terminated
/// and no extraneous console window flashes on Windows.
pub fn configure_command_for_process_tree(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            });
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
    }
}

/// Cross-platform handle to terminate an entire spawned process tree.
#[derive(Clone)]
pub struct ProcessTreeHandle {
    pid: u32,
    #[cfg(windows)]
    job: std::sync::Arc<WindowsJobGuard>,
}

#[cfg(windows)]
struct WindowsJobGuard {
    handle: std::sync::Mutex<windows_sys::Win32::Foundation::HANDLE>,
}

#[cfg(windows)]
impl WindowsJobGuard {
    fn create_and_assign(pid: u32) -> Self {
        use std::ffi::c_void;
        use std::mem::{size_of, zeroed};
        use std::ptr::null;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };

        let job: HANDLE = unsafe { CreateJobObjectW(null(), null()) };
        if job == 0 {
            return Self {
                handle: std::sync::Mutex::new(0),
            };
        }

        unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );

            let proc_handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if proc_handle != 0 {
                let assigned = AssignProcessToJobObject(job, proc_handle);
                let _ = CloseHandle(proc_handle);
                if assigned == 0 {
                    let _ = CloseHandle(job);
                    return Self {
                        handle: std::sync::Mutex::new(0),
                    };
                }
            } else {
                let _ = CloseHandle(job);
                return Self {
                    handle: std::sync::Mutex::new(0),
                };
            }
        }

        Self {
            handle: std::sync::Mutex::new(job),
        }
    }

    fn terminate(&self, pid: u32) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        if let Ok(guard) = self.handle.lock() {
            if *guard != 0 {
                unsafe {
                    let _ = TerminateJobObject(*guard, 1);
                }
                return;
            }
        }
        // Fallback if process could not be assigned to a Job Object
        let mut kill_cmd = Command::new("taskkill");
        kill_cmd
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_command_for_process_tree(&mut kill_cmd);
        let _ = kill_cmd.status();
    }
}

#[cfg(windows)]
impl Drop for WindowsJobGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if let Ok(mut guard) = self.handle.lock() {
            if *guard != 0 {
                unsafe {
                    let _ = CloseHandle(*guard);
                }
                *guard = 0;
            }
        }
    }
}

impl ProcessTreeHandle {
    pub fn attach(child: &Child) -> Self {
        let pid = child.id();
        #[cfg(windows)]
        {
            Self {
                pid,
                job: std::sync::Arc::new(WindowsJobGuard::create_and_assign(pid)),
            }
        }
        #[cfg(not(windows))]
        {
            Self { pid }
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn terminate(&self) {
        #[cfg(unix)]
        {
            use std::time::Duration;
            let pgid = -(self.pid as libc::pid_t);
            unsafe {
                libc::kill(pgid, libc::SIGTERM);
            }
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(800));
                unsafe {
                    libc::kill(pgid, libc::SIGKILL);
                }
            });
        }

        #[cfg(windows)]
        {
            self.job.terminate(self.pid);
        }
    }
}

// ============================================================================
// Cross-Platform Trash & Desktop App Launchers
// ============================================================================

/// Moves a file or directory into the OS trash / recycle bin, falling back to deletion.
pub fn move_to_trash(path: &Path) -> KernelResult<()> {
    if !path.exists() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let trash = PathBuf::from(home).join(".Trash");
            if trash.is_dir() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "kova-item".into());
                let ts = chrono::Utc::now().timestamp_millis();
                let dest = trash.join(format!("{name}-{ts}"));
                if fs::rename(path, &dest).is_ok() {
                    return Ok(());
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let trash_files = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|d| PathBuf::from(d).join("Trash").join("files"))
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share/Trash/files"))
            });
        if let Some(files_dir) = trash_files {
            if fs::create_dir_all(&files_dir).is_ok() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "kova-item".into());
                let ts = chrono::Utc::now().timestamp_millis();
                let dest = files_dir.join(format!("{name}-{ts}"));
                if fs::rename(path, &dest).is_ok() {
                    return Ok(());
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let escaped = path.to_string_lossy().replace('\'', "''");
        let ps_method = if path.is_dir() {
            format!(
                "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
            )
        } else {
            format!(
                "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
            )
        };
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_method])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_command_for_process_tree(&mut cmd);
        if let Ok(status) = cmd.status() {
            if status.success() && !path.exists() {
                return Ok(());
            }
        }
    }

    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Reveals a file or opens a directory in the OS native file manager.
pub fn open_in_file_manager(path: &Path) -> KernelResult<()> {
    if !path.exists() {
        return Err(KernelError::NotFound(format!(
            "路径不存在：{}",
            path.display()
        )));
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(path);
        } else {
            cmd.arg(path);
        }
        cmd.spawn()
            .map_err(|e| KernelError::Execution(format!("无法打开访达：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("explorer");
        if path.is_file() {
            cmd.arg(format!("/select,{}", path.display()));
        } else {
            cmd.arg(path);
        }
        cmd.spawn()
            .map_err(|e| KernelError::Execution(format!("无法打开资源管理器：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法打开文件管理器：{e}")))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Err(KernelError::Execution(
            "当前系统暂不支持打开文件管理器".into(),
        ))
    }
}

/// Opens a file with the user's preferred external application, optionally jumping to a line
/// when a line-aware editor CLI (e.g. VS Code `code`) is available.
pub fn open_in_external_app(path: &Path, line: Option<u32>) -> KernelResult<()> {
    if !path.exists() {
        return Err(KernelError::NotFound(format!(
            "文件不存在：{}",
            path.display()
        )));
    }

    if let Some(line_num) = line.filter(|&l| l > 0) {
        if let Some(code_bin) = find_executable_in_path("code") {
            let target = format!("{}:{line_num}", path.display());
            let mut cmd = Command::new(code_bin);
            cmd.args(["--goto", &target])
                .env("PATH", resolved_user_path());
            if cmd.spawn().is_ok() {
                return Ok(());
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法调用系统应用打开：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法调用系统应用打开：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法调用系统应用打开：{e}")))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Err(KernelError::Execution(
            "当前系统暂不支持调用外部应用打开".into(),
        ))
    }
}

/// Opens an external OS terminal emulator at the given directory.
pub fn open_in_external_terminal(dir: &Path) -> KernelResult<()> {
    let target = if dir.is_file() {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    if !target.is_dir() {
        return Err(KernelError::NotFound(format!(
            "目录不存在：{}",
            target.display()
        )));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .args(["-a", "Terminal"])
            .arg(target)
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法打开系统终端：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(wt) = find_executable_in_path("wt") {
            if Command::new(wt).arg("-d").arg(target).spawn().is_ok() {
                return Ok(());
            }
        }
        Command::new("cmd")
            .args([
                "/C",
                "start",
                "",
                "/D",
                &target.to_string_lossy(),
                "powershell.exe",
            ])
            .spawn()
            .map_err(|e| KernelError::Execution(format!("无法打开系统终端：{e}")))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let dir_str = target.to_string_lossy().into_owned();
        let candidates: &[(&str, Vec<String>)] = &[
            ("x-terminal-emulator", vec![]),
            (
                "gnome-terminal",
                vec![format!("--working-directory={dir_str}")],
            ),
            ("konsole", vec!["--workdir".into(), dir_str.clone()]),
            (
                "xfce4-terminal",
                vec![format!("--working-directory={dir_str}")],
            ),
            (
                "alacritty",
                vec!["--working-directory".into(), dir_str.clone()],
            ),
            ("kitty", vec!["--directory".into(), dir_str.clone()]),
            ("xterm", vec![]),
        ];

        for (bin, args) in candidates {
            if let Some(exe) = find_executable_in_path(bin) {
                if Command::new(exe)
                    .args(args)
                    .current_dir(target)
                    .spawn()
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }
        Err(KernelError::Execution(
            "未检测到可用的 Linux 终端程序".into(),
        ))
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Err(KernelError::Execution(
            "当前系统暂不支持打开外部终端".into(),
        ))
    }
}
