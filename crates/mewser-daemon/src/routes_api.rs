use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use mewser_core::{
    save_config, CoreConfig, MasterDnsLaunchSpec, MasterDnsProfile, Socks5Auth, TunnelState,
    TunnelTransport,
};
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tokio_stream::StreamExt;

use crate::error::DaemonError;
use crate::state::DaemonState;

const SECRET_MASK: &str = "********";
const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize)]
pub struct StatusResponse {
    pub tunnel_state: TunnelState,
    pub selected_profile_id: Option<String>,
    pub has_gateway_token: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigPayload {
    #[serde(default)]
    pub selected_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<MasterDnsProfile>,
    #[serde(default)]
    pub gateway_auth_token: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
}

pub async fn status_handler(State(state): State<Arc<DaemonState>>) -> Json<StatusResponse> {
    let cfg = state.config.read().await;
    let has_gateway_token = cfg
        .gateway_auth_token
        .as_deref()
        .is_some_and(|t| !t.is_empty());
    Json(StatusResponse {
        tunnel_state: state.controller.current_state(),
        selected_profile_id: cfg.selected_profile_id.clone(),
        has_gateway_token,
    })
}

pub async fn get_config_handler(State(state): State<Arc<DaemonState>>) -> Json<ConfigPayload> {
    let cfg = state.config.read().await;
    Json(mask_config(&cfg))
}

pub async fn post_config_handler(
    State(state): State<Arc<DaemonState>>,
    Json(incoming): Json<ConfigPayload>,
) -> Result<Json<ConfigPayload>, DaemonError> {
    let existing = state.config.read().await.clone();
    let merged = merge_config(&existing, incoming);
    save_config(&state.config_path, &merged)?;
    let masked = mask_config(&merged);
    *state.config.write().await = merged;
    Ok(Json(masked))
}

pub async fn connect_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<StatusResponse>, DaemonError> {
    let Some(binary_path) = state.masterdns_binary.clone() else {
        return Err(DaemonError::BadRequest(
            "MasterDNS binary path is not configured".into(),
        ));
    };
    let (cfg, profile) = state.active_profile().await?;
    let listen_endpoint = match &profile.transport {
        TunnelTransport::FixedTcp { endpoint } => *endpoint,
        TunnelTransport::Socks5 { proxy_addr, .. } => *proxy_addr,
    };

    let mut args = vec!["--domain".into(), profile.domain.clone()];
    for resolver in &profile.resolvers {
        args.push("--resolver".into());
        args.push(resolver.clone());
    }
    if !profile.encryption_key.is_empty() {
        args.push("--key".into());
        args.push(profile.encryption_key.clone());
    }
    args.extend(profile.extra_args.clone());

    let mut secrets_to_redact = Vec::new();
    if !profile.encryption_key.is_empty() {
        secrets_to_redact.push(profile.encryption_key.clone());
    }
    if let TunnelTransport::Socks5 {
        auth: Some(auth), ..
    } = &profile.transport
    {
        if !auth.password.is_empty() {
            secrets_to_redact.push(auth.password.clone());
        }
    }
    if let Some(tok) = &cfg.gateway_auth_token {
        if !tok.is_empty() {
            secrets_to_redact.push(tok.clone());
        }
    }

    let spec = MasterDnsLaunchSpec {
        binary_path,
        args,
        listen_endpoint,
        ready_timeout: DEFAULT_READY_TIMEOUT,
        secrets_to_redact,
    };
    state.controller.start(spec).await?;

    Ok(Json(StatusResponse {
        tunnel_state: state.controller.current_state(),
        selected_profile_id: cfg.selected_profile_id,
        has_gateway_token: cfg
            .gateway_auth_token
            .as_deref()
            .is_some_and(|t| !t.is_empty()),
    }))
}

pub async fn disconnect_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<StatusResponse>, DaemonError> {
    state.controller.stop().await?;
    let cfg = state.config.read().await;
    Ok(Json(StatusResponse {
        tunnel_state: state.controller.current_state(),
        selected_profile_id: cfg.selected_profile_id.clone(),
        has_gateway_token: cfg
            .gateway_auth_token
            .as_deref()
            .is_some_and(|t| !t.is_empty()),
    }))
}

pub async fn events_handler(
    State(state): State<Arc<DaemonState>>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let state_rx = state.controller.subscribe_state();
    let logs_rx = state.controller.subscribe_logs();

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

    Sse::new(state_stream.merge(log_stream)).keep_alive(KeepAlive::default())
}

fn mask_config(cfg: &CoreConfig) -> ConfigPayload {
    let profiles = cfg
        .profiles
        .iter()
        .map(|p| {
            let mut masked = p.clone();
            if !masked.encryption_key.is_empty() {
                masked.encryption_key = SECRET_MASK.into();
            }
            if let TunnelTransport::Socks5 {
                auth: Some(auth), ..
            } = &mut masked.transport
            {
                if !auth.password.is_empty() {
                    auth.password = SECRET_MASK.into();
                }
            }
            masked
        })
        .collect();

    let gateway_auth_token = cfg
        .gateway_auth_token
        .as_deref()
        .filter(|t| !t.is_empty())
        .map(|_| SECRET_MASK.into());

    ConfigPayload {
        selected_profile_id: cfg.selected_profile_id.clone(),
        profiles,
        gateway_auth_token,
        timeout_secs: Some(cfg.timeout_secs),
        max_response_bytes: Some(cfg.max_response_bytes),
    }
}

fn merge_config(existing: &CoreConfig, incoming: ConfigPayload) -> CoreConfig {
    let gateway_auth_token = match incoming.gateway_auth_token {
        Some(ref tok) if is_masked_or_empty(tok) => existing.gateway_auth_token.clone(),
        None => existing.gateway_auth_token.clone(),
        Some(tok) => Some(tok),
    };

    let profiles = incoming
        .profiles
        .into_iter()
        .map(|mut prof| {
            if let Some(prev) = existing.profiles.iter().find(|p| p.id == prof.id) {
                if is_masked_or_empty(&prof.encryption_key) {
                    prof.encryption_key = prev.encryption_key.clone();
                }
                if let (
                    TunnelTransport::Socks5 {
                        auth: Some(Socks5Auth { password, .. }),
                        ..
                    },
                    TunnelTransport::Socks5 {
                        auth: Some(prev_auth),
                        ..
                    },
                ) = (&mut prof.transport, &prev.transport)
                {
                    if is_masked_or_empty(password) {
                        *password = prev_auth.password.clone();
                    }
                }
            }
            prof
        })
        .collect();

    CoreConfig {
        selected_profile_id: incoming.selected_profile_id,
        profiles,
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

fn is_masked_or_empty(s: &str) -> bool {
    s.is_empty() || s == SECRET_MASK
}
