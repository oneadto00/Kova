//! Lightweight cross-platform local IPC transport, NDJSON framing, role handshake,
//! and atomic daemon auto-spawn for Kova v2.

pub mod client;
pub mod error;
pub mod framing;
pub mod server;
pub mod transport;

pub use client::{EventSubscription, IpcClient, SpawnConfig};
pub use error::IpcError;
pub use server::{IpcHandler, IpcServer};
pub use transport::{default_kova_home, ensure_secure_dir, IpcEndpoint};

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use kova_protocol::rpc::{ClientKind, RpcError};
    use kova_protocol::scope::ExecutionScope;
    use kova_protocol::telemetry::{EventEnvelope, KernelEvent, LogEntry, LogLevel};
    use serde_json::{json, Value};
    use tokio::sync::{broadcast, watch};

    use super::*;

    struct MockHandler {
        events: Mutex<VecDeque<EventEnvelope>>,
        tx: broadcast::Sender<EventEnvelope>,
        max_ring: usize,
    }

    impl MockHandler {
        fn new(max_ring: usize) -> Self {
            let (tx, _) = broadcast::channel(64);
            Self {
                events: Mutex::new(VecDeque::new()),
                tx,
                max_ring,
            }
        }

        fn push_event(&self, seq: u64, msg: &str) {
            let env = EventEnvelope {
                seq,
                timestamp_ms: seq * 1000,
                scope: ExecutionScope::global(),
                payload: KernelEvent::LogAppended {
                    entry: LogEntry {
                        seq,
                        timestamp_ms: seq * 1000,
                        scope: ExecutionScope::global(),
                        source: "mock".to_string(),
                        level: LogLevel::Info,
                        message: msg.to_string(),
                    },
                },
            };
            let mut guard = self.events.lock().unwrap();
            if guard.len() >= self.max_ring {
                guard.pop_front();
            }
            guard.push_back(env.clone());
            let _ = self.tx.send(env);
        }
    }

    impl IpcHandler for MockHandler {
        fn handle_rpc<'a>(
            &'a self,
            client_kind: ClientKind,
            method: &'a str,
            params: Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
            Box::pin(async move {
                match method {
                    "echo" => Ok(json!({
                        "clientKind": client_kind.as_str(),
                        "params": params,
                    })),
                    "fail" => Err(RpcError::unauthorized("denied")),
                    _ => Err(RpcError::not_found(format!("unknown method: {method}"))),
                }
            })
        }

        fn subscribe_events(
            &self,
            from_seq: u64,
        ) -> (Vec<EventEnvelope>, bool, broadcast::Receiver<EventEnvelope>) {
            let rx = self.tx.subscribe();
            let guard = self.events.lock().unwrap();
            let oldest = guard.front().map(|e| e.seq);
            let cursor_expired = oldest.is_some_and(|min_seq| from_seq > 0 && from_seq < min_seq);
            let replayed = guard
                .iter()
                .filter(|e| e.seq >= from_seq)
                .cloned()
                .collect();
            (replayed, cursor_expired, rx)
        }
    }

    #[tokio::test]
    async fn loopback_multiplexed_rpc_and_event_resubscribe() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = IpcEndpoint::default_for_home(dir.path());
        let handler = Arc::new(MockHandler::new(3));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let server = IpcServer::bind(&endpoint).unwrap();
        let server_handler = Arc::clone(&handler);
        let server_handle = tokio::spawn(async move {
            server.serve(server_handler, shutdown_rx).await.unwrap();
        });

        // Concurrent client connections & multiplexed RPC calls.
        let mut tasks = Vec::new();
        for i in 0..8u64 {
            let ep = endpoint.clone();
            tasks.push(tokio::spawn(async move {
                let client = IpcClient::connect(ep, ClientKind::CliInteractive)
                    .await
                    .unwrap();
                let res = client.call("echo", json!({"idx": i})).await.unwrap();
                assert_eq!(res["clientKind"], "cli-interactive");
                assert_eq!(res["params"]["idx"], i);
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }

        // Verify RPC error propagation.
        let client = IpcClient::connect(endpoint.clone(), ClientKind::McpAgent)
            .await
            .unwrap();
        let err = client.call("fail", json!({})).await.unwrap_err();
        assert!(matches!(err, IpcError::Rpc(_)));

        // Event subscription replay + live push.
        handler.push_event(1, "ev-1");
        handler.push_event(2, "ev-2");
        let mut sub = client.subscribe_events(1).await.unwrap();
        assert!(!sub.cursor_expired);
        assert_eq!(sub.recv().await.unwrap().seq, 1);
        assert_eq!(sub.recv().await.unwrap().seq, 2);

        handler.push_event(3, "ev-3");
        let live = tokio::time::timeout(Duration::from_secs(2), sub.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.seq, 3);

        // Overflow ring buffer and reconnect with stale cursor -> cursor_expired == true.
        handler.push_event(4, "ev-4");
        handler.push_event(5, "ev-5");
        handler.push_event(6, "ev-6");
        let (_client2, mut sub2) = client.reconnect_and_resubscribe(1).await.unwrap();
        assert!(sub2.cursor_expired);
        let next_ev = sub2.recv().await.unwrap();
        assert_eq!(next_ev.seq, 4);

        let _ = shutdown_tx.send(true);
        let _ = server_handle.await;
    }
}
