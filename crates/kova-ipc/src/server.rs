use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use kova_protocol::rpc::{
    ClientKind, IpcFrame, RpcError, RpcResponse, ServerHello, PROTOCOL_VERSION,
};
use kova_protocol::telemetry::EventEnvelope;
use kova_protocol::KOVA_VERSION;
use serde_json::Value;
use tokio::io::BufReader;
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use crate::error::IpcError;
use crate::framing::{read_frame, write_frame};
use crate::transport::{IpcEndpoint, IpcListener, IpcStream};

/// Handler implemented by `kovad` / `KovaKernel` to serve local IPC clients.
pub trait IpcHandler: Send + Sync + 'static {
    fn handle_rpc<'a>(
        &'a self,
        client_kind: ClientKind,
        method: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>>;

    /// Returns `(replayed_events, cursor_expired, live_receiver)` starting at `from_seq`.
    fn subscribe_events(
        &self,
        from_seq: u64,
    ) -> (Vec<EventEnvelope>, bool, broadcast::Receiver<EventEnvelope>);
}

/// Multiplexed local IPC server hosting RPC calls and seq-based event subscriptions.
pub struct IpcServer {
    listener: IpcListener,
}

impl IpcServer {
    pub fn bind(endpoint: &IpcEndpoint) -> Result<Self, IpcError> {
        let listener = IpcListener::bind(endpoint)?;
        Ok(Self { listener })
    }

    /// Runs the accept loop until `shutdown_rx` signals `true`.
    pub async fn serve<H>(
        mut self,
        handler: Arc<H>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), IpcError>
    where
        H: IpcHandler,
    {
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = self.listener.accept() => {
                    match accepted {
                        Ok(stream) => {
                            let h = Arc::clone(&handler);
                            let mut conn_shutdown = shutdown_rx.clone();
                            tokio::spawn(async move {
                                tokio::select! {
                                    _ = handle_connection(stream, h) => {}
                                    _ = conn_shutdown.changed() => {}
                                }
                            });
                        }
                        Err(err) => {
                            if *shutdown_rx.borrow() {
                                break;
                            }
                            eprintln!("kova-ipc accept error: {err}");
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

async fn handle_connection<H>(stream: IpcStream, handler: Arc<H>) -> Result<(), IpcError>
where
    H: IpcHandler,
{
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    // 1. Perform strict ClientHello -> ServerHello handshake.
    let hello = match read_frame(&mut reader).await? {
        Some(IpcFrame::Hello(hello)) => hello,
        Some(_) => {
            return Err(IpcError::HandshakeFailed(
                "expected ClientHello as first IPC frame".to_string(),
            ));
        }
        None => return Ok(()),
    };

    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(IpcError::HandshakeFailed(format!(
            "protocol mismatch: client={}, server={PROTOCOL_VERSION}",
            hello.protocol_version
        )));
    }

    let welcome = ServerHello {
        daemon_version: KOVA_VERSION.to_string(),
        daemon_pid: std::process::id(),
        session_id: Uuid::new_v4().to_string(),
    };
    write_frame(&mut write_half, &IpcFrame::Welcome(welcome)).await?;

    let client_kind = hello.client_kind;
    let (out_tx, mut out_rx) = mpsc::channel::<IpcFrame>(256);

    // Dedicated writer task serializing outbound frames cleanly.
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if write_frame(&mut write_half, &frame).await.is_err() {
                break;
            }
        }
    });

    let mut sub_task: Option<tokio::task::JoinHandle<()>> = None;

    // 2. Multiplexed reader loop.
    loop {
        let frame = match read_frame(&mut reader).await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(_) => break,
        };

        match frame {
            IpcFrame::Ping => {
                let _ = out_tx.send(IpcFrame::Pong).await;
            }
            IpcFrame::Request(req) => {
                let h = Arc::clone(&handler);
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let resp = match h.handle_rpc(client_kind, &req.method, req.params).await {
                        Ok(val) => RpcResponse::ok(req.id, val),
                        Err(err) => RpcResponse::err(req.id, err),
                    };
                    let _ = tx.send(IpcFrame::Response(resp)).await;
                });
            }
            IpcFrame::Subscribe { from_seq } => {
                if let Some(prev) = sub_task.take() {
                    prev.abort();
                }

                let (replayed, cursor_expired, mut live_rx) = handler.subscribe_events(from_seq);
                let start_seq = replayed.first().map(|e| e.seq).unwrap_or(from_seq);

                if out_tx
                    .send(IpcFrame::SubscribeAck {
                        start_seq,
                        cursor_expired,
                    })
                    .await
                    .is_err()
                {
                    break;
                }

                let tx = out_tx.clone();
                sub_task = Some(tokio::spawn(async move {
                    let mut last_sent_seq = 0u64;
                    for event in replayed {
                        last_sent_seq = last_sent_seq.max(event.seq);
                        if tx.send(IpcFrame::Event(event)).await.is_err() {
                            return;
                        }
                    }

                    loop {
                        match live_rx.recv().await {
                            Ok(event) => {
                                if event.seq <= last_sent_seq {
                                    continue;
                                }
                                last_sent_seq = event.seq;
                                if tx.send(IpcFrame::Event(event)).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                // Client can detect seq gap and re-sync via snapshot.
                                continue;
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }));
            }
            IpcFrame::Hello(_)
            | IpcFrame::Welcome(_)
            | IpcFrame::Response(_)
            | IpcFrame::SubscribeAck { .. }
            | IpcFrame::Event(_)
            | IpcFrame::Pong => {}
        }
    }

    if let Some(task) = sub_task {
        task.abort();
    }
    drop(out_tx);
    let _ = writer_task.await;
    Ok(())
}
