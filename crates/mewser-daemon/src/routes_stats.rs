use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::Json;
use mewser_core::FetchMetrics;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::state::DaemonState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StatsSnapshot {
    pub requests_count: u64,
    pub total_wire_bytes: u64,
    pub total_raw_bytes: u64,
    pub last_latency_ms: u64,
    pub last_wire_bytes: u64,
    pub last_raw_bytes: u64,
}

pub struct StatsState {
    inner: Mutex<StatsSnapshot>,
    events_tx: broadcast::Sender<StatsSnapshot>,
}

impl Default for StatsState {
    fn default() -> Self {
        Self::new()
    }
}

impl StatsState {
    pub fn new() -> Self {
        let (events_tx, _) = broadcast::channel(64);
        Self {
            inner: Mutex::new(StatsSnapshot::default()),
            events_tx,
        }
    }

    pub fn record(&self, metrics: FetchMetrics) {
        let snap = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.requests_count = guard.requests_count.saturating_add(1);
            guard.total_wire_bytes = guard.total_wire_bytes.saturating_add(metrics.wire_bytes);
            guard.total_raw_bytes = guard.total_raw_bytes.saturating_add(metrics.raw_bytes);
            guard.last_latency_ms = metrics.latency_ms;
            guard.last_wire_bytes = metrics.wire_bytes;
            guard.last_raw_bytes = metrics.raw_bytes;
            *guard
        };
        let _ = self.events_tx.send(snap);
    }

    pub fn snapshot(&self) -> StatsSnapshot {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StatsSnapshot> {
        self.events_tx.subscribe()
    }
}

pub async fn stats_handler(State(state): State<Arc<DaemonState>>) -> Json<StatsSnapshot> {
    Json(state.stats.snapshot())
}
