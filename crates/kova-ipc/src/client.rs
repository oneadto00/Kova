use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kova_protocol::rpc::{
    ClientHello, ClientKind, IpcFrame, RpcId, RpcRequest, RpcResponse, ServerHello,
    PROTOCOL_VERSION,
};
use kova_protocol::telemetry::EventEnvelope;
use serde_json::Value;
use tokio::io::BufReader;
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::error::IpcError;
use crate::framing::{read_frame, write_frame};
use crate::transport::{connect_stream, default_kova_home, ensure_secure_dir, IpcEndpoint};

/// Configuration controlling atomic auto-spawning of `kovad`.
#[derive(Debug, Clone)]
pub struct SpawnConfig {
    pub kova_home: PathBuf,
    pub endpoint: IpcEndpoint,
    pub daemon_bin: Option<PathBuf>,
    pub startup_timeout: Duration,
}

impl SpawnConfig {
    pub fn for_home(kova_home: PathBuf) -> Self {
        let endpoint = IpcEndpoint::default_for_home(&kova_home);
        Self {
            kova_home,
            endpoint,
            daemon_bin: None,
            startup_timeout: Duration::from_secs(10),
        }
    }

    pub fn default_user() -> Self {
        Self::for_home(default_kova_home())
    }
}

/// Active event stream subscription handle with cursor-expiration signal.
pub struct EventSubscription {
    pub start_seq: u64,
    pub cursor_expired: bool,
    receiver: mpsc::Receiver<EventEnvelope>,
}

impl EventSubscription {
    pub async fn recv(&mut self) -> Option<EventEnvelope> {
        self.receiver.recv().await
    }
}

type PendingMap = Arc<Mutex<HashMap<RpcId, oneshot::Sender<RpcResponse>>>>;
type SubAckSlot = Arc<Mutex<Option<oneshot::Sender<(u64, bool)>>>>;
type EventSinkSlot = Arc<Mutex<Option<mpsc::Sender<EventEnvelope>>>>;

/// Multiplexed thin-client connection to `kovad`.
pub struct IpcClient {
    endpoint: IpcEndpoint,
    client_kind: ClientKind,
    spawn_config: Option<SpawnConfig>,
    server_hello: ServerHello,
    out_tx: mpsc::Sender<IpcFrame>,
    next_id: AtomicU64,
    pending: PendingMap,
    sub_ack: SubAckSlot,
    event_sink: EventSinkSlot,
    reader_task: tokio::task::JoinHandle<()>,
    writer_task: tokio::task::JoinHandle<()>,
}

impl IpcClient {
    /// Connects directly to an already-running `kovad` endpoint and performs the role handshake.
    pub async fn connect(endpoint: IpcEndpoint, client_kind: ClientKind) -> Result<Self, IpcError> {
        Self::connect_internal(endpoint, client_kind, None).await
    }

    /// Connects to `kovad`, atomically auto-spawning a single detached instance if unreachable.
    pub async fn connect_or_spawn(
        client_kind: ClientKind,
        spawn_config: SpawnConfig,
    ) -> Result<Self, IpcError> {
        if let Ok(client) = Self::connect_internal(
            spawn_config.endpoint.clone(),
            client_kind,
            Some(spawn_config.clone()),
        )
        .await
        {
            return Ok(client);
        }

        ensure_secure_dir(&spawn_config.kova_home)?;

        // Serialize concurrent client spawn attempts via an exclusive file lock.
        let spawn_lock_path = spawn_config.kova_home.join("kovad.spawn.lock");
        let spawn_lock = tokio::task::spawn_blocking(move || -> Result<std::fs::File, IpcError> {
            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&spawn_lock_path)?;
            file.lock()?;
            Ok(file)
        })
        .await
        .map_err(|err| IpcError::SpawnFailed(format!("lock worker panicked: {err}")))??;

        // Re-check connection after acquiring the spawn lock (another client may have finished spawning).
        if let Ok(client) = Self::connect_internal(
            spawn_config.endpoint.clone(),
            client_kind,
            Some(spawn_config.clone()),
        )
        .await
        {
            drop(spawn_lock);
            return Ok(client);
        }

        // Check whether a `kovad` instance already holds `kovad.lock`.
        let daemon_lock_path = spawn_config.kova_home.join("kovad.lock");
        let daemon_already_locked = probe_daemon_lock_held(&daemon_lock_path)?;

        if !daemon_already_locked {
            spawn_detached_daemon(&spawn_config)?;
        }

        // Poll with short backoff until daemon accepts connections.
        let deadline = Instant::now() + spawn_config.startup_timeout;
        let mut backoff = Duration::from_millis(25);
        let mut last_err = None;

        while Instant::now() < deadline {
            match Self::connect_internal(
                spawn_config.endpoint.clone(),
                client_kind,
                Some(spawn_config.clone()),
            )
            .await
            {
                Ok(client) => {
                    drop(spawn_lock);
                    return Ok(client);
                }
                Err(err) => {
                    last_err = Some(err);
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_millis(250));
                }
            }
        }

        drop(spawn_lock);
        Err(IpcError::Timeout(format!(
            "timed out waiting for kovad at {:?}: {}",
            spawn_config.endpoint,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no response".to_string())
        )))
    }

    async fn connect_internal(
        endpoint: IpcEndpoint,
        client_kind: ClientKind,
        spawn_config: Option<SpawnConfig>,
    ) -> Result<Self, IpcError> {
        let stream = connect_stream(&endpoint).await?;
        let (read_half, mut write_half) = tokio::io::split(stream);
        let mut reader = BufReader::new(read_half);

        let hello = ClientHello {
            client_kind,
            protocol_version: PROTOCOL_VERSION.to_string(),
            pid: std::process::id(),
        };
        write_frame(&mut write_half, &IpcFrame::Hello(hello)).await?;

        let server_hello = match read_frame(&mut reader).await? {
            Some(IpcFrame::Welcome(welcome)) => welcome,
            Some(other) => {
                return Err(IpcError::HandshakeFailed(format!(
                    "expected Welcome frame, got {other:?}"
                )));
            }
            None => {
                return Err(IpcError::HandshakeFailed(
                    "connection closed during handshake".to_string(),
                ));
            }
        };

        let (out_tx, mut out_rx) = mpsc::channel::<IpcFrame>(128);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let sub_ack: SubAckSlot = Arc::new(Mutex::new(None));
        let event_sink: EventSinkSlot = Arc::new(Mutex::new(None));

        let writer_task = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                if write_frame(&mut write_half, &frame).await.is_err() {
                    break;
                }
            }
        });

        let pending_clone = Arc::clone(&pending);
        let sub_ack_clone = Arc::clone(&sub_ack);
        let event_sink_clone = Arc::clone(&event_sink);
        let reader_task = tokio::spawn(async move {
            while let Ok(Some(frame)) = read_frame(&mut reader).await {
                match frame {
                    IpcFrame::Response(resp) => {
                        let tx = pending_clone.lock().await.remove(&resp.id);
                        if let Some(tx) = tx {
                            let _ = tx.send(resp);
                        }
                    }
                    IpcFrame::SubscribeAck {
                        start_seq,
                        cursor_expired,
                    } => {
                        if let Some(tx) = sub_ack_clone.lock().await.take() {
                            let _ = tx.send((start_seq, cursor_expired));
                        }
                    }
                    IpcFrame::Event(event) => {
                        let sink = event_sink_clone.lock().await.clone();
                        if let Some(tx) = sink {
                            let _ = tx.send(event).await;
                        }
                    }
                    _ => {}
                }
            }
            // Clear pending waiters on disconnect so callers receive IpcError::Disconnected.
            pending_clone.lock().await.clear();
            sub_ack_clone.lock().await.take();
            event_sink_clone.lock().await.take();
        });

        Ok(Self {
            endpoint,
            client_kind,
            spawn_config,
            server_hello,
            out_tx,
            next_id: AtomicU64::new(1),
            pending,
            sub_ack,
            event_sink,
            reader_task,
            writer_task,
        })
    }

    pub fn server_hello(&self) -> &ServerHello {
        &self.server_hello
    }

    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Issues a JSON-RPC 2.0 request to `kovad` and awaits its correlated response.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, IpcError> {
        self.call_with_timeout(method, params, Duration::from_secs(60))
            .await
    }

    /// Issues a JSON-RPC 2.0 request with a caller-specified timeout.
    pub async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, IpcError> {
        let id = RpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = RpcRequest::new(id.clone(), method, params);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);

        if self.out_tx.send(IpcFrame::Request(req)).await.is_err() {
            self.pending.lock().await.remove(&id);
            return Err(IpcError::Disconnected);
        }

        let resp = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(_)) => return Err(IpcError::Disconnected),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                return Err(IpcError::Timeout(format!(
                    "RPC method `{method}` timed out after {}ms",
                    timeout.as_millis()
                )));
            }
        };

        if let Some(err) = resp.error {
            return Err(IpcError::Rpc(err));
        }

        Ok(resp.result.unwrap_or(Value::Null))
    }

    /// Subscribes to daemon events starting at `from_seq` (inclusive).
    pub async fn subscribe_events(&self, from_seq: u64) -> Result<EventSubscription, IpcError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        let (ev_tx, ev_rx) = mpsc::channel(256);

        *self.sub_ack.lock().await = Some(ack_tx);
        *self.event_sink.lock().await = Some(ev_tx);

        if self
            .out_tx
            .send(IpcFrame::Subscribe { from_seq })
            .await
            .is_err()
        {
            *self.sub_ack.lock().await = None;
            *self.event_sink.lock().await = None;
            return Err(IpcError::Disconnected);
        }

        let (start_seq, cursor_expired) =
            match tokio::time::timeout(Duration::from_secs(10), ack_rx).await {
                Ok(Ok(ack)) => ack,
                Ok(Err(_)) => return Err(IpcError::Disconnected),
                Err(_) => {
                    return Err(IpcError::Timeout(
                        "timed out waiting for SubscribeAck".to_string(),
                    ))
                }
            };

        Ok(EventSubscription {
            start_seq,
            cursor_expired,
            receiver: ev_rx,
        })
    }

    /// Reconnects to `kovad` (spawning if configured) and resumes event subscription from `from_seq`.
    /// Callers should inspect `subscription.cursor_expired` and re-fetch a full snapshot if `true`.
    pub async fn reconnect_and_resubscribe(
        &self,
        from_seq: u64,
    ) -> Result<(Self, EventSubscription), IpcError> {
        let client = if let Some(cfg) = &self.spawn_config {
            Self::connect_or_spawn(self.client_kind, cfg.clone()).await?
        } else {
            Self::connect(self.endpoint.clone(), self.client_kind).await?
        };
        let sub = client.subscribe_events(from_seq).await?;
        Ok((client, sub))
    }
}

impl Drop for IpcClient {
    fn drop(&mut self) {
        self.reader_task.abort();
        self.writer_task.abort();
    }
}

fn probe_daemon_lock_held(lock_path: &Path) -> Result<bool, IpcError> {
    if !lock_path.exists() {
        return Ok(false);
    }
    let file = OpenOptions::new().read(true).write(true).open(lock_path)?;
    match file.try_lock() {
        Ok(()) => {
            // Immediately release lock so the spawned kovad can acquire it.
            drop(file);
            Ok(false)
        }
        Err(_) => Ok(true),
    }
}

fn resolve_daemon_binary(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    if let Some(env_bin) = std::env::var_os("KOVAD_BIN") {
        if !env_bin.is_empty() {
            return PathBuf::from(env_bin);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate_name = if cfg!(windows) { "kovad.exe" } else { "kovad" };
            let sibling = dir.join(candidate_name);
            if sibling.exists() {
                return sibling;
            }
            // During `cargo test`, test binaries live in `target/debug/deps/`.
            if let Some(parent_dir) = dir.parent() {
                let parent_sibling = parent_dir.join(candidate_name);
                if parent_sibling.exists() {
                    return parent_sibling;
                }
            }
        }
    }
    PathBuf::from(if cfg!(windows) { "kovad.exe" } else { "kovad" })
}

fn spawn_detached_daemon(config: &SpawnConfig) -> Result<(), IpcError> {
    let bin = resolve_daemon_binary(config.daemon_bin.as_deref());
    let mut cmd = Command::new(&bin);
    cmd.args([
        "--home",
        &config.kova_home.to_string_lossy(),
        "--socket",
        &config.endpoint.to_flag_string(),
        "--foreground",
    ]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn().map_err(|err| {
        IpcError::SpawnFailed(format!(
            "failed to launch kovad binary `{}`: {err}",
            bin.display()
        ))
    })?;
    Ok(())
}
