use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use clap::Parser;
use kova_ipc::{ensure_secure_dir, IpcEndpoint, IpcServer};
use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::KOVA_VERSION;

#[derive(Debug, Parser)]
#[command(name = "kovad", version = KOVA_VERSION, about = "Kova v2 resident user-level microkernel daemon")]
struct Args {
    /// Override KOVA_HOME directory (defaults to $KOVA_HOME or ~/.kova).
    #[arg(long)]
    home: Option<PathBuf>,

    /// Override local IPC socket path (Unix) or named pipe (Windows).
    #[arg(long)]
    socket: Option<String>,

    /// Run in foreground (default when spawned by clients or service supervisors).
    #[arg(long)]
    foreground: bool,

    /// Additional module search directories (repeatable).
    #[arg(long = "module-dir")]
    module_dirs: Vec<PathBuf>,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    if let Err(err) = run(args).await {
        eprintln!("kovad fatal error: {err}");
        std::process::exit(1);
    }
}

async fn run(args: Args) -> Result<(), String> {
    let kova_home = kova_kernel::platform::resolve_kova_home(args.home.as_deref());
    ensure_secure_dir(&kova_home).map_err(|e| format!("failed preparing KOVA_HOME: {e}"))?;

    // Acquire exclusive single-instance daemon lock (`$KOVA_HOME/kovad.lock`).
    let lock_path = kova_home.join("kovad.lock");
    let mut lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("failed opening daemon lock {}: {e}", lock_path.display()))?;

    lock_file.try_lock().map_err(|_| {
        format!(
            "another kovad instance is already running for `{}`",
            kova_home.display()
        )
    })?;

    let _ = lock_file.set_len(0);
    let _ = writeln!(lock_file, "{}", std::process::id());
    let _ = lock_file.flush();

    let endpoint = match args.socket {
        Some(raw) => IpcEndpoint::from_override(&raw),
        None => IpcEndpoint::default_for_home(&kova_home),
    };

    let mut extra_dirs = args.module_dirs;
    if let Ok(env_dirs) = std::env::var("KOVA_MODULE_DIRS") {
        for p in std::env::split_paths(&env_dirs) {
            if !p.as_os_str().is_empty() {
                extra_dirs.push(p);
            }
        }
    }

    let kernel = KovaKernel::boot(KernelConfig {
        kova_home: kova_home.clone(),
        extra_module_dirs: extra_dirs,
    })
    .await
    .map_err(|e| format!("kernel boot failed: {e}"))?;

    let server = IpcServer::bind(&endpoint).map_err(|e| format!("IPC bind failed: {e}"))?;
    let mut rpc_shutdown_rx = kernel.shutdown_receiver();

    let (server_stop_tx, server_stop_rx) = tokio::sync::watch::channel(false);
    let server_kernel = std::sync::Arc::clone(&kernel);
    let server_task = tokio::spawn(async move {
        if let Err(err) = server.serve(server_kernel, server_stop_rx).await {
            eprintln!("kovad IPC server error: {err}");
        }
    });

    // Wait for either OS termination signal (SIGINT/SIGTERM) or `daemon.shutdown` RPC.
    wait_for_shutdown_signal(&mut rpc_shutdown_rx).await;

    let _ = server_stop_tx.send(true);
    kernel.shutdown().await;
    let _ = server_task.await;

    // Clean up socket and release single-instance lock file.
    #[cfg(unix)]
    if let IpcEndpoint::UnixSocket(ref sock_path) = endpoint {
        let _ = std::fs::remove_file(sock_path);
    }
    drop(lock_file);
    let _ = std::fs::remove_file(&lock_path);
    Ok(())
}

async fn wait_for_shutdown_signal(rpc_shutdown: &mut tokio::sync::watch::Receiver<bool>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sigint = signal(SignalKind::interrupt()).ok();

        tokio::select! {
            _ = async {
                while !*rpc_shutdown.borrow() {
                    if rpc_shutdown.changed().await.is_err() {
                        break;
                    }
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sigint {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = async {
                while !*rpc_shutdown.borrow() {
                    if rpc_shutdown.changed().await.is_err() {
                        break;
                    }
                }
            } => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
}
