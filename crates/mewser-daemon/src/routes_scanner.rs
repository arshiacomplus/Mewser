use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Json;
use mewser_core::{
    parse_resolver_list, rank_results, scan_resolvers, ResolverResult, ResolverStatus,
    ScanCancelToken, ScanOptions, DEFAULT_CONCURRENCY, DEFAULT_MAX_ENDPOINTS, DEFAULT_PROBES,
    DEFAULT_TIMEOUT_MS, MAX_CONCURRENCY, MIN_CONCURRENCY,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, RwLock};

use crate::error::DaemonError;
use crate::state::DaemonState;

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScanSnapshot {
    pub scan_id: u64,
    pub running: bool,
    pub cancelled: bool,
    pub total: usize,
    pub tested: usize,
    pub healthy: usize,
    pub truncated: usize,
    pub results: Vec<ResolverResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgressPayload {
    pub scan_id: u64,
    pub running: bool,
    pub tested: usize,
    pub total: usize,
    pub healthy: usize,
    pub truncated: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<ResolverResult>,
}

#[derive(Debug, Clone)]
pub enum ScanEvent {
    Progress(ScanProgressPayload),
    Done(ScanSnapshot),
}

pub struct ScannerState {
    snapshot: Arc<RwLock<ScanSnapshot>>,
    active: Mutex<Option<(u64, ScanCancelToken)>>,
    events_tx: broadcast::Sender<ScanEvent>,
    next_id: AtomicU64,
}

impl Default for ScannerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ScannerState {
    pub fn new() -> Self {
        let (events_tx, _) = broadcast::channel(64);
        Self {
            snapshot: Arc::new(RwLock::new(ScanSnapshot::default())),
            active: Mutex::new(None),
            events_tx,
            next_id: AtomicU64::new(1),
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ScanEvent> {
        self.events_tx.subscribe()
    }

    pub async fn snapshot(&self) -> ScanSnapshot {
        self.snapshot.read().await.clone()
    }

    pub fn cancel_active(&self) -> Option<u64> {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((id, token)) = guard.take() {
            token.cancel();
            return Some(id);
        }
        None
    }

    fn begin_scan(&self, total: usize, truncated: usize) -> (u64, ScanCancelToken, ScanSnapshot) {
        let scan_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let token = ScanCancelToken::new();
        {
            let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, prev)) = guard.replace((scan_id, token.clone())) {
                prev.cancel();
            }
        }
        let initial = ScanSnapshot {
            scan_id,
            running: true,
            cancelled: false,
            total,
            tested: 0,
            healthy: 0,
            truncated,
            results: Vec::new(),
        };
        (scan_id, token, initial)
    }

    fn clear_if_active(&self, scan_id: u64) {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(id, _)| *id == scan_id) {
            *guard = None;
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct StartScanRequest {
    pub resolvers_raw: String,
    #[serde(default)]
    pub tunnel_domain: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub concurrency: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct StartScanResponse {
    pub scan_id: u64,
    pub total: usize,
    pub truncated: usize,
}

pub async fn start_scan_handler(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<StartScanRequest>,
) -> Result<Json<StartScanResponse>, DaemonError> {
    let parsed = parse_resolver_list(&req.resolvers_raw, DEFAULT_MAX_ENDPOINTS);
    if parsed.endpoints.is_empty() {
        return Err(DaemonError::BadRequest(
            "no valid DNS resolver addresses found".into(),
        ));
    }

    let timeout_ms = req
        .timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(150, 10_000);
    let concurrency = req
        .concurrency
        .unwrap_or(DEFAULT_CONCURRENCY)
        .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
    let total = parsed.endpoints.len();
    let truncated = parsed.truncated;

    let opts = ScanOptions {
        tunnel_domain: req
            .tunnel_domain
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty()),
        timeout: Duration::from_millis(timeout_ms),
        concurrency,
        probes: DEFAULT_PROBES,
    };

    let scanner = Arc::clone(&state.scanner);
    let (scan_id, token, initial) = scanner.begin_scan(total, truncated);
    *scanner.snapshot.write().await = initial;

    let _ = scanner
        .events_tx
        .send(ScanEvent::Progress(ScanProgressPayload {
            scan_id,
            running: true,
            tested: 0,
            total,
            healthy: 0,
            truncated,
            latest: None,
        }));

    let progress_state = Arc::new(Mutex::new((
        0usize,
        0usize,
        Instant::now() - PROGRESS_THROTTLE,
    )));
    let snapshot_for_cb = Arc::clone(&scanner.snapshot);
    let tx_for_cb = scanner.events_tx.clone();
    let progress_for_cb = Arc::clone(&progress_state);
    let cancel_for_cb = token.clone();
    let cancel_for_finish = token.clone();

    tokio::spawn(async move {
        let results = scan_resolvers(parsed.endpoints, opts, token, move |res| {
            let (tested, healthy, should_emit) = {
                let mut guard = progress_for_cb.lock().unwrap_or_else(|e| e.into_inner());
                guard.0 += 1;
                if res.status == ResolverStatus::Healthy {
                    guard.1 += 1;
                }
                let emit =
                    guard.0 == 1 || guard.0 == total || guard.2.elapsed() >= PROGRESS_THROTTLE;
                if emit {
                    guard.2 = Instant::now();
                }
                (guard.0, guard.1, emit)
            };

            if let Ok(mut snap) = snapshot_for_cb.try_write() {
                if snap.scan_id == scan_id {
                    snap.tested = tested;
                    snap.healthy = healthy;
                    snap.results.push(res.clone());
                    rank_results(&mut snap.results);
                }
            }

            if should_emit && !cancel_for_cb.is_cancelled() {
                let _ = tx_for_cb.send(ScanEvent::Progress(ScanProgressPayload {
                    scan_id,
                    running: true,
                    tested,
                    total,
                    healthy,
                    truncated,
                    latest: Some(res.clone()),
                }));
            }
        })
        .await;

        let cancelled = cancel_for_finish.is_cancelled();
        let healthy = results
            .iter()
            .filter(|r| r.status == ResolverStatus::Healthy)
            .count();
        let final_snap = ScanSnapshot {
            scan_id,
            running: false,
            cancelled,
            total,
            tested: results.len(),
            healthy,
            truncated,
            results,
        };

        scanner.clear_if_active(scan_id);
        let mut snap = scanner.snapshot.write().await;
        if snap.scan_id == scan_id {
            *snap = final_snap.clone();
            drop(snap);
            let _ = scanner.events_tx.send(ScanEvent::Done(final_snap));
        }
    });

    Ok(Json(StartScanResponse {
        scan_id,
        total,
        truncated,
    }))
}

pub async fn cancel_scan_handler(State(state): State<Arc<DaemonState>>) -> Json<ScanSnapshot> {
    if let Some(id) = state.scanner.cancel_active() {
        let mut snap = state.scanner.snapshot.write().await;
        if snap.scan_id == id {
            snap.running = false;
            snap.cancelled = true;
            let cloned = snap.clone();
            drop(snap);
            let _ = state
                .scanner
                .events_tx
                .send(ScanEvent::Done(cloned.clone()));
            return Json(cloned);
        }
    }
    Json(state.scanner.snapshot().await)
}

pub async fn scan_status_handler(State(state): State<Arc<DaemonState>>) -> Json<ScanSnapshot> {
    Json(state.scanner.snapshot().await)
}
