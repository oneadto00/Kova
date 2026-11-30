use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use kova_protocol::scope::ExecutionScope;
use kova_protocol::telemetry::{EventEnvelope, KernelEvent};
use tokio::sync::broadcast;

use crate::platform::now_ms;

/// Number of recent events retained in memory for seq-based client catch-up replay.
const EVENT_REPLAY_CAPACITY: usize = 4096;

/// Monotonic seq-numbered event bus supporting live fan-out and replay/expiration detection.
pub struct EventBus {
    next_seq: AtomicU64,
    ring: Mutex<VecDeque<EventEnvelope>>,
    tx: broadcast::Sender<EventEnvelope>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self {
            next_seq: AtomicU64::new(1),
            ring: Mutex::new(VecDeque::with_capacity(EVENT_REPLAY_CAPACITY)),
            tx,
        }
    }

    pub fn current_seq(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst).saturating_sub(1)
    }

    /// Publishes an event with a strictly monotonic `seq` number.
    pub fn emit(&self, scope: ExecutionScope, payload: KernelEvent) -> EventEnvelope {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let env = EventEnvelope {
            seq,
            timestamp_ms: now_ms(),
            scope,
            payload,
        };
        {
            let mut ring = self.ring.lock().unwrap();
            if ring.len() >= EVENT_REPLAY_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(env.clone());
        }
        let _ = self.tx.send(env.clone());
        env
    }

    /// Subscribes from `from_seq` (inclusive), returning `(replayed, cursor_expired, live_rx)`.
    pub fn subscribe(
        &self,
        from_seq: u64,
    ) -> (Vec<EventEnvelope>, bool, broadcast::Receiver<EventEnvelope>) {
        let rx = self.tx.subscribe();
        let ring = self.ring.lock().unwrap();
        let oldest = ring.front().map(|e| e.seq);
        let cursor_expired = oldest.is_some_and(|min_seq| from_seq > 0 && from_seq < min_seq);
        let replayed = ring.iter().filter(|e| e.seq >= from_seq).cloned().collect();
        (replayed, cursor_expired, rx)
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}
