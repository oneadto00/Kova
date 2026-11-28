use kova_kernel::{
    default_ipc_endpoint, dispatch_agent_method, platform, IpcClient, KernelError, KernelPaths,
    KernelResult, KovaKernel,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const IPC_CONNECT_TIMEOUT_MS: u64 = 300;

/// Dual-mode Kova client for `kova-mcp`:
/// 1. Prefers connecting to the running Kova Desktop shared-host IPC endpoint (UDS / Named Pipe)
///    so live managed services, real-time diagnostics, PTY terminals, and serial monitors are shared.
/// 2. Seamlessly falls back to opening `KovaKernel` directly in headless standalone mode when
///    the Desktop app is not running.
pub struct KovaMcpClient {
    home_dir: PathBuf,
    endpoint: String,
    builtin_modules_dir: PathBuf,
    ipc: Option<IpcClient>,
    standalone: Option<KovaKernel>,
}

impl KovaMcpClient {
    pub fn new() -> KernelResult<Self> {
        let home_dir = platform::default_home_dir()?;
        let endpoint = default_ipc_endpoint(&home_dir);
        let builtin_modules_dir = locate_builtin_modules_dir(&home_dir);
        Ok(Self {
            home_dir,
            endpoint,
            builtin_modules_dir,
            ipc: None,
            standalone: None,
        })
    }

    /// Attempts to connect to the live local Desktop IPC host and send a `ping`.
    pub fn probe_host(&mut self) -> Option<Value> {
        if let Some(ref mut client) = self.ipc {
            if let Ok(val) = client.ping() {
                return Some(val);
            }
            self.ipc = None;
        }
        if let Ok(mut client) = IpcClient::connect(&self.endpoint, IPC_CONNECT_TIMEOUT_MS) {
            if let Ok(val) = client.ping() {
                self.ipc = Some(client);
                return Some(val);
            }
        }
        None
    }

    /// Executes an agent/IPC method, preferring desktop-host IPC and falling back to standalone kernel.
    pub fn call(&mut self, method: &str, params: Value) -> KernelResult<(Value, String)> {
        // 1. Try existing live IPC connection first
        if let Some(ref mut client) = self.ipc {
            match client.call(method, params.clone()) {
                Ok(val) => return Ok((val, "desktop-host".to_string())),
                Err(KernelError::Io(_)) => {
                    // Host may have restarted or closed the socket; drop and retry connect below
                    self.ipc = None;
                }
                Err(app_err) => return Err(app_err),
            }
        }

        // 2. Try establishing a fresh IPC connection to the local Desktop host
        if let Ok(mut client) = IpcClient::connect(&self.endpoint, IPC_CONNECT_TIMEOUT_MS) {
            match client.call(method, params.clone()) {
                Ok(val) => {
                    self.ipc = Some(client);
                    return Ok((val, "desktop-host".to_string()));
                }
                Err(KernelError::Io(_)) => {
                    // Fall through to standalone mode
                }
                Err(app_err) => {
                    self.ipc = Some(client);
                    return Err(app_err);
                }
            }
        }

        // 3. Offline fallback: open KovaKernel directly in headless standalone mode
        let kernel = self.ensure_standalone_kernel()?;
        let val = dispatch_agent_method(kernel, method, params, "standalone", None)?;
        Ok((val, "standalone".to_string()))
    }

    fn ensure_standalone_kernel(&mut self) -> KernelResult<&KovaKernel> {
        if self.standalone.is_none() {
            let paths =
                KernelPaths::from_dirs(self.home_dir.clone(), self.builtin_modules_dir.clone());
            let kernel = KovaKernel::open(paths)?;
            self.standalone = Some(kernel);
        }
        Ok(self.standalone.as_ref().expect("standalone kernel initialized"))
    }

    /// Runs local health diagnostics (`kova-mcp --self-check`).
    pub fn self_check(&mut self) -> Value {
        let host_ping = self.probe_host();
        let host_online = host_ping.is_some();
        let mode = if host_online {
            "desktop-host"
        } else {
            "standalone"
        };

        let home_exists = self.home_dir.is_dir();
        let home_readable = if home_exists {
            std::fs::read_dir(&self.home_dir).is_ok()
        } else {
            self.home_dir
                .parent()
                .map(|p| p.is_dir() && std::fs::read_dir(p).is_ok())
                .unwrap_or(false)
        };

        // In standalone mode, verify that opening the SQLite kernel succeeds cleanly
        let mut standalone_error: Option<String> = None;
        let standalone_ready = if host_online {
            true
        } else {
            match self.ensure_standalone_kernel() {
                Ok(_) => true,
                Err(e) => {
                    standalone_error = Some(e.to_string());
                    false
                }
            }
        };

        let binary_path = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "kova-mcp".into());

        json!({
            "ok": home_readable && (host_online || standalone_ready),
            "mode": mode,
            "hostOnline": host_online,
            "endpoint": self.endpoint,
            "homeDir": self.home_dir.to_string_lossy(),
            "homeDirExists": home_exists,
            "homeDirReadable": home_readable,
            "os": platform::current_os(),
            "arch": platform::current_arch(),
            "version": env!("CARGO_PKG_VERSION"),
            "binaryPath": binary_path,
            "toolCount": 9,
            "host": host_ping,
            "error": standalone_error,
        })
    }
}

impl Drop for KovaMcpClient {
    fn drop(&mut self) {
        if let Some(ref kernel) = self.standalone {
            kernel.shutdown();
        }
    }
}

fn locate_builtin_modules_dir(home_dir: &Path) -> PathBuf {
    if let Ok(env_dir) = std::env::var("KOVA_BUILTIN_MODULES_DIR") {
        let p = PathBuf::from(env_dir.trim());
        if p.is_dir() {
            return p;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            // macOS .app bundle: Kova.app/Contents/MacOS/kova-mcp -> ../Resources/modules
            let mac_res = exe_dir.join("../Resources/modules");
            if mac_res.is_dir() {
                return mac_res;
            }
            // Windows / Linux sibling modules directory
            let sibling = exe_dir.join("modules");
            if sibling.is_dir() {
                return sibling;
            }
            // Dev workspace target/{debug,release}/kova-mcp -> ../../modules
            let dev_ws = exe_dir.join("../../modules");
            if dev_ws.is_dir() {
                return dev_ws;
            }
        }
    }
    let manifest_rel = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules");
    if manifest_rel.is_dir() {
        return manifest_rel;
    }
    home_dir.join("builtin-modules")
}
