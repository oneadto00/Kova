use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kova_protocol::rpc::RpcError;
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::process::{Child, Command};

use crate::platform::now_secs;

/// Persisted process lease used to safely reconcile orphan processes after a daemon crash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessLease {
    pub pid: u32,
    pub pgid_or_job: i64,
    pub start_time_secs: u64,
    pub exe_path: String,
    pub kind: String,
    pub owner_id: String,
    pub created_at: u64,
}

/// Platform handle representing an isolated process tree (Unix PGID / Windows Job Object).
pub struct ManagedProcess {
    pub child: Child,
    pub pid: u32,
    pub pgid_or_job: i64,
    pub start_time_secs: u64,
    pub exe_path: String,
    #[cfg(windows)]
    job_handle: Option<isize>,
}

impl ManagedProcess {
    pub fn to_lease(&self, kind: &str, owner_id: &str) -> ProcessLease {
        ProcessLease {
            pid: self.pid,
            pgid_or_job: self.pgid_or_job,
            start_time_secs: self.start_time_secs,
            exe_path: self.exe_path.clone(),
            kind: kind.to_string(),
            owner_id: owner_id.to_string(),
            created_at: now_secs(),
        }
    }
}

#[cfg(windows)]
impl Drop for ManagedProcess {
    fn drop(&mut self) {
        if let Some(handle) = self.job_handle.take() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(handle as _);
            }
        }
    }
}

/// Spawns a subprocess in its own OS process group / Job Object using strict argument vectors.
/// Never invokes a shell string.
pub fn spawn_managed_process(
    exe: &str,
    args: &[String],
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
    pipe_stdin: bool,
    pipe_stdout: bool,
    pipe_stderr: bool,
) -> Result<ManagedProcess, RpcError> {
    let mut cmd = Command::new(exe);
    cmd.args(args);

    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    for (k, v) in env {
        cmd.env(k, v);
    }

    cmd.stdin(if pipe_stdin {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(if pipe_stdout {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stderr(if pipe_stderr {
        Stdio::piped()
    } else {
        Stdio::null()
    });

    #[cfg(unix)]
    {
        // Safe in Rust std: places child into its own process group (pgid == pid).
        cmd.process_group(0);
    }

    let child = cmd
        .spawn()
        .map_err(|e| RpcError::internal(format!("failed to spawn `{exe}`: {e}")))?;

    let pid = child
        .id()
        .ok_or_else(|| RpcError::internal(format!("spawned `{exe}` exited before pid capture")))?;

    #[cfg(unix)]
    let pgid_or_job = pid as i64;

    #[cfg(windows)]
    let (pgid_or_job, job_handle) = attach_windows_job_object(pid)?;

    let (start_time_secs, detected_exe) =
        inspect_process_identity(pid).unwrap_or_else(|| (now_secs(), exe.to_string()));

    Ok(ManagedProcess {
        child,
        pid,
        pgid_or_job,
        start_time_secs,
        exe_path: detected_exe,
        #[cfg(windows)]
        job_handle,
    })
}

/// Queries OS process start time (epoch seconds) and executable path for PID reuse protection.
pub fn inspect_process_identity(pid: u32) -> Option<(u64, String)> {
    let mut sys = System::new();
    let target = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[target]),
        true,
        ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::OnlyIfNotSet),
    );
    let proc = sys.process(target)?;
    let exe = proc
        .exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| proc.name().to_string_lossy().into_owned());
    Some((proc.start_time(), exe))
}

/// Returns true if the process with `pid` is currently running.
pub fn is_process_alive(pid: u32) -> bool {
    let mut sys = System::new();
    let target = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[target]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(target).is_some()
}

/// Gracefully terminates an entire process tree (`SIGTERM -> SIGKILL` on Unix PGID,
/// or `TerminateJobObject` / `TerminateProcess` on Windows).
pub async fn terminate_process_tree(pid: u32, pgid_or_job: i64, grace: Duration) {
    #[cfg(unix)]
    {
        let pgid = if pgid_or_job > 0 {
            pgid_or_job as libc::pid_t
        } else {
            pid as libc::pid_t
        };

        // First send SIGTERM to the entire process group.
        unsafe {
            let _ = libc::killpg(pgid, libc::SIGTERM);
        }

        let deadline = tokio::time::Instant::now() + grace;
        while tokio::time::Instant::now() < deadline {
            if !is_pgid_or_pid_alive(pid, pgid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        // Escalate to SIGKILL for the entire process group (including grandchildren).
        unsafe {
            let _ = libc::killpg(pgid, libc::SIGKILL);
            let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }

    #[cfg(windows)]
    {
        let _ = (pgid_or_job, grace);
        let mut sys = System::new();
        let target = Pid::from_u32(pid);
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing(),
        );
        if let Some(proc) = sys.process(target) {
            let _ = proc.kill();
        }
    }
}

#[cfg(unix)]
fn is_pgid_or_pid_alive(pid: u32, pgid: libc::pid_t) -> bool {
    // `kill(-pgid, 0)` returns 0 or EPERM if any process in the group still exists.
    let rc = unsafe { libc::killpg(pgid, 0) };
    if rc == 0 {
        return true;
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EPERM) {
        return true;
    }
    is_process_alive(pid)
}

/// Verifies whether a persisted lease matches a live process without PID-reuse false positives.
/// Returns `true` if verified as a genuine Kova orphan and terminated.
pub async fn verify_and_reap_orphan(lease: &ProcessLease) -> bool {
    let Some((live_start, live_exe)) = inspect_process_identity(lease.pid) else {
        return false;
    };

    // Guard against PID reuse: start_time must match within ±2 seconds.
    let delta = live_start.abs_diff(lease.start_time_secs);
    if delta > 2 {
        return false;
    }

    // Also guard executable basename if both recorded and live exe are non-empty.
    if !lease.exe_path.is_empty() && !live_exe.is_empty() {
        let recorded_name = Path::new(&lease.exe_path)
            .file_name()
            .and_then(|s| s.to_str());
        let live_name = Path::new(&live_exe).file_name().and_then(|s| s.to_str());
        if let (Some(r), Some(l)) = (recorded_name, live_name) {
            if r != l {
                return false;
            }
        }
    }

    terminate_process_tree(lease.pid, lease.pgid_or_job, Duration::from_secs(2)).await;
    true
}

#[cfg(windows)]
fn attach_windows_job_object(pid: u32) -> Result<(i64, Option<isize>), RpcError> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Ok((pid as i64, None));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );

        let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if !proc.is_null() {
            let _ = AssignProcessToJobObject(job, proc);
            CloseHandle(proc);
        }
        Ok((pid as i64, Some(job as isize)))
    }
}
