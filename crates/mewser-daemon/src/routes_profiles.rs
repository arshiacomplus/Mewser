use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use mewser_core::{
    decode_profile_uri, encode_profile_uri, generate_profile_id, normalize_gateway_url,
    save_config, validate_proxy_url, ConnectionBackend, CoreConfig, Profile,
};
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;
use crate::state::DaemonState;

#[derive(Serialize)]
pub struct ProfilesResponse {
    pub active_profile_id: Option<String>,
    pub auto_failover: bool,
    pub profiles: Vec<Profile>,
}

#[derive(Deserialize)]
pub struct SelectProfileRequest {
    pub id: String,
}

#[derive(Deserialize)]
pub struct ImportUriRequest {
    pub uri: String,
}

#[derive(Serialize)]
pub struct ImportUriResponse {
    pub profile: Profile,
    pub active_profile_id: Option<String>,
    pub profiles: Vec<Profile>,
}

#[derive(Serialize)]
pub struct ExportUriResponse {
    pub uri: String,
    pub profile_id: String,
    pub profile_name: String,
}

pub async fn list_profiles_handler(
    State(state): State<Arc<DaemonState>>,
) -> Json<ProfilesResponse> {
    let cfg = state.config.read().await;
    Json(to_profiles_response(&cfg))
}

pub async fn upsert_profile_handler(
    State(state): State<Arc<DaemonState>>,
    Json(mut profile): Json<Profile>,
) -> Result<Json<ProfilesResponse>, DaemonError> {
    profile.name = profile.name.trim().to_string();
    if profile.name.is_empty() {
        return Err(DaemonError::BadRequest(
            "profile name cannot be empty".into(),
        ));
    }
    if profile.id.trim().is_empty() {
        profile.id = generate_profile_id(&profile.name);
    } else {
        profile.id = profile.id.trim().to_string();
    }
    profile.gateway_auth_token = profile
        .gateway_auth_token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());

    validate_backend(&mut profile.backend)?;

    let mut cfg = state.config.read().await.clone();
    if let Some(slot) = cfg.profiles.iter_mut().find(|p| p.id == profile.id) {
        *slot = profile.clone();
    } else {
        cfg.profiles.push(profile.clone());
    }
    if cfg.active_profile_id.is_none() {
        cfg.active_profile_id = Some(profile.id);
    }

    save_config(&state.config_path, &cfg)?;
    let resp = to_profiles_response(&cfg);
    *state.config.write().await = cfg;
    Ok(Json(resp))
}

pub async fn select_profile_handler(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<SelectProfileRequest>,
) -> Result<Json<ProfilesResponse>, DaemonError> {
    let id = req.id.trim();
    let mut cfg = state.config.read().await.clone();
    if !cfg.profiles.iter().any(|p| p.id == id) {
        return Err(DaemonError::NotFound);
    }
    cfg.active_profile_id = Some(id.to_string());
    save_config(&state.config_path, &cfg)?;
    let resp = to_profiles_response(&cfg);
    *state.config.write().await = cfg;
    Ok(Json(resp))
}

pub async fn delete_profile_handler(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<ProfilesResponse>, DaemonError> {
    let mut cfg = state.config.read().await.clone();
    let before = cfg.profiles.len();
    cfg.profiles.retain(|p| p.id != id);
    if cfg.profiles.len() == before {
        return Err(DaemonError::NotFound);
    }
    if cfg.active_profile_id.as_deref() == Some(id.as_str()) {
        cfg.active_profile_id = cfg.profiles.first().map(|p| p.id.clone());
    }
    save_config(&state.config_path, &cfg)?;
    let resp = to_profiles_response(&cfg);
    *state.config.write().await = cfg;
    Ok(Json(resp))
}

pub async fn import_uri_handler(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<ImportUriRequest>,
) -> Result<Json<ImportUriResponse>, DaemonError> {
    let profile = decode_profile_uri(&req.uri)?;
    let mut cfg = state.config.read().await.clone();
    cfg.profiles.push(profile.clone());
    cfg.active_profile_id = Some(profile.id.clone());
    save_config(&state.config_path, &cfg)?;
    let resp = ImportUriResponse {
        profile,
        active_profile_id: cfg.active_profile_id.clone(),
        profiles: cfg.profiles.clone(),
    };
    *state.config.write().await = cfg;
    Ok(Json(resp))
}

pub async fn export_uri_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<ExportUriResponse>, DaemonError> {
    let (cfg, mut profile) = state.active_profile().await?;
    profile.gateway_auth_token = profile.effective_auth_token(cfg.gateway_auth_token.as_deref());
    let uri = encode_profile_uri(&profile)?;
    Ok(Json(ExportUriResponse {
        uri,
        profile_id: profile.id,
        profile_name: profile.name,
    }))
}

fn validate_backend(backend: &mut ConnectionBackend) -> Result<(), DaemonError> {
    match backend {
        ConnectionBackend::MasterDns {
            domain,
            encryption_method,
            ..
        } => {
            *domain = domain.trim().to_string();
            if domain.is_empty() {
                return Err(DaemonError::BadRequest(
                    "MasterDNS domain cannot be empty".into(),
                ));
            }
            if *encryption_method > 5 {
                return Err(DaemonError::BadRequest(
                    "encryption_method must be 0..=5".into(),
                ));
            }
        }
        ConnectionBackend::CustomProxy {
            proxy_url,
            gateway_endpoint,
        } => {
            let parsed_proxy = validate_proxy_url(proxy_url)?;
            *proxy_url = parsed_proxy.into();
            *gateway_endpoint = normalize_gateway_url(gateway_endpoint)?;
        }
        ConnectionBackend::Direct { gateway_endpoint } => {
            *gateway_endpoint = normalize_gateway_url(gateway_endpoint)?;
        }
    }
    Ok(())
}

fn to_profiles_response(cfg: &CoreConfig) -> ProfilesResponse {
    ProfilesResponse {
        active_profile_id: cfg.active_profile_id.clone(),
        auto_failover: cfg.auto_failover,
        profiles: cfg.profiles.clone(),
    }
}
