use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use mewser_core::{save_config, ConnectionBackend, CoreConfig, Profile, TunnelState};
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tokio_stream::StreamExt;

use crate::error::DaemonError;
use crate::routes_scanner::ScanEvent;
use crate::state::DaemonState;

#[derive(Serialize)]
pub struct StatusResponse {
    pub tunnel_state: TunnelState,
    pub active_profile_id: Option<String>,
    pub active_backend: Option<String>,
    pub auto_failover: bool,
    pub has_gateway_token: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigPayload {
    #[serde(default)]
    pub active_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub auto_failover: Option<bool>,
    #[serde(default)]
    pub gateway_auth_token: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
}

pub async fn status_handler(State(state): State<Arc<DaemonState>>) -> Json<StatusResponse> {
    let cfg = state.config.read().await;
    Json(build_status(&state, &cfg))
}

pub async fn get_config_handler(State(state): State<Arc<DaemonState>>) -> Json<ConfigPayload> {
    let cfg = state.config.read().await;
    Json(config_to_payload(&cfg))
}

pub async fn post_config_handler(
    State(state): State<Arc<DaemonState>>,
    Json(incoming): Json<ConfigPayload>,
) -> Result<Json<ConfigPayload>, DaemonError> {
    let existing = state.config.read().await.clone();
    let merged = merge_config(&existing, incoming);
    save_config(&state.config_path, &merged)?;
    let response = config_to_payload(&merged);
    *state.config.write().await = merged;
    Ok(Json(response))
}

pub async fn connect_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<StatusResponse>, DaemonError> {
    let (cfg, profile) = state.active_profile().await?;

    match &profile.backend {
        ConnectionBackend::MasterDns { .. } => {
            let Some(binary_path) = state.masterdns_binary.clone() else {
                return Err(DaemonError::BadRequest(
                    "MasterDNS binary path is not configured".into(),
                ));
            };
            let mdns = profile
                .as_masterdns()
                .ok_or_else(|| DaemonError::Config("invalid MasterDNS profile".into()))?;
            let mut extra_secrets = Vec::new();
            if let Some(tok) = profile.effective_auth_token(cfg.gateway_auth_token.as_deref()) {
                extra_secrets.push(tok);
            }
            let runtime_dir = state.config_path.parent().map(|p| p.join("run"));
            let ready_timeout = Duration::from_secs(cfg.timeout_secs.clamp(15, 120));
            state
                .controller
                .start_profile(
                    binary_path,
                    &mdns,
                    ready_timeout,
                    &extra_secrets,
                    runtime_dir.as_deref(),
                )
                .await?;

            let client = state.build_gateway_client_for(&cfg, &profile)?;
            if let Err(err) = client.health().await {
                if let Err(stop_err) = state.controller.stop().await {
                    state.controller.emit_log(format!(
                        "failed to stop tunnel after health error: {stop_err}"
                    ));
                }
                let msg = format!("gateway health check failed: {err}");
                state
                    .controller
                    .set_external_state(TunnelState::Failed(msg.clone()));
                return Err(DaemonError::Core(err));
            }
        }
        ConnectionBackend::CustomProxy { .. } | ConnectionBackend::Direct { .. } => {
            state.controller.stop().await?;
            state.controller.set_external_state(TunnelState::Starting);
            let client = match state.build_gateway_client_for(&cfg, &profile) {
                Ok(c) => c,
                Err(err) => {
                    state
                        .controller
                        .set_external_state(TunnelState::Failed(err.to_string()));
                    return Err(err);
                }
            };
            let label = format!("{} ({})", profile.name, client.base_url());
            if let Err(err) = client.health().await {
                let msg = err.to_string();
                state
                    .controller
                    .set_external_state(TunnelState::Failed(msg));
                return Err(DaemonError::Core(err));
            }
            state
                .controller
                .set_external_state(TunnelState::ConnectedExternal { label });
        }
    }

    Ok(Json(build_status(&state, &cfg)))
}

pub async fn disconnect_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<StatusResponse>, DaemonError> {
    state.controller.stop().await?;
    let cfg = state.config.read().await;
    Ok(Json(build_status(&state, &cfg)))
}

pub async fn events_handler(
    State(state): State<Arc<DaemonState>>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let state_rx = state.controller.subscribe_state();
    let logs_rx = state.controller.subscribe_logs();
    let scan_rx = state.scanner.subscribe_events();
    let stats_rx = state.stats.subscribe();

    let state_stream = WatchStream::new(state_rx).map(|st| {
        let data = serde_json::to_string(&st).unwrap_or_else(|_| "\"Disconnected\"".into());
        Ok::<Event, Infallible>(Event::default().event("state").data(data))
    });

    let log_stream = BroadcastStream::new(logs_rx).filter_map(|item| match item {
        Ok(line) => Some(Ok::<Event, Infallible>(
            Event::default().event("log").data(line),
        )),
        Err(_) => None,
    });

    let scan_stream = BroadcastStream::new(scan_rx).filter_map(|item| match item {
        Ok(ScanEvent::Progress(payload)) => {
            let data = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
            Some(Ok::<Event, Infallible>(
                Event::default().event("scan_progress").data(data),
            ))
        }
        Ok(ScanEvent::Done(snap)) => {
            let data = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
            Some(Ok::<Event, Infallible>(
                Event::default().event("scan_done").data(data),
            ))
        }
        Err(_) => None,
    });

    let stats_stream = BroadcastStream::new(stats_rx).filter_map(|item| match item {
        Ok(snap) => {
            let data = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
            Some(Ok::<Event, Infallible>(
                Event::default().event("stats").data(data),
            ))
        }
        Err(_) => None,
    });

    Sse::new(
        state_stream
            .merge(log_stream)
            .merge(scan_stream)
            .merge(stats_stream),
    )
    .keep_alive(KeepAlive::default())
}

fn build_status(state: &DaemonState, cfg: &CoreConfig) -> StatusResponse {
    let active = cfg
        .active_profile_id
        .as_deref()
        .and_then(|id| cfg.profiles.iter().find(|p| p.id == id))
        .or_else(|| cfg.profiles.first());
    let has_gateway_token = active
        .and_then(|p| p.effective_auth_token(cfg.gateway_auth_token.as_deref()))
        .is_some();
    StatusResponse {
        tunnel_state: state.controller.current_state(),
        active_profile_id: cfg.active_profile_id.clone(),
        active_backend: active.map(|p| p.backend_kind().to_string()),
        auto_failover: cfg.auto_failover,
        has_gateway_token,
    }
}

fn config_to_payload(cfg: &CoreConfig) -> ConfigPayload {
    ConfigPayload {
        active_profile_id: cfg.active_profile_id.clone(),
        profiles: cfg.profiles.clone(),
        auto_failover: Some(cfg.auto_failover),
        gateway_auth_token: cfg.gateway_auth_token.clone(),
        timeout_secs: Some(cfg.timeout_secs),
        max_response_bytes: Some(cfg.max_response_bytes),
    }
}

fn merge_config(existing: &CoreConfig, incoming: ConfigPayload) -> CoreConfig {
    let gateway_auth_token = incoming
        .gateway_auth_token
        .map(|tok| tok.trim().to_string())
        .filter(|tok| !tok.is_empty());
    let mut active_profile_id = incoming.active_profile_id;
    if active_profile_id.is_none() {
        active_profile_id = incoming.profiles.first().map(|p| p.id.clone());
    }

    CoreConfig {
        active_profile_id,
        profiles: incoming.profiles,
        auto_failover: incoming.auto_failover.unwrap_or(existing.auto_failover),
        gateway_auth_token,
        timeout_secs: incoming
            .timeout_secs
            .unwrap_or(existing.timeout_secs)
            .max(1),
        max_response_bytes: incoming
            .max_response_bytes
            .unwrap_or(existing.max_response_bytes),
    }
}
