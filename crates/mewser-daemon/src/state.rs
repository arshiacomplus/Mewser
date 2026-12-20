use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mewser_core::{
    CoreConfig, GatewayClient, GatewayClientConfig, MasterDnsController, MasterDnsProfile,
};
use tokio::sync::RwLock;

use crate::auth::AuthState;
use crate::error::DaemonError;

pub struct DaemonState {
    pub config: RwLock<CoreConfig>,
    pub config_path: PathBuf,
    pub masterdns_binary: Option<PathBuf>,
    pub controller: Arc<MasterDnsController>,
    pub allow_loopback_target: bool,
    pub auth: Arc<AuthState>,
}

impl DaemonState {
    pub async fn active_profile(&self) -> Result<(CoreConfig, MasterDnsProfile), DaemonError> {
        let cfg = self.config.read().await.clone();
        let profile = select_profile(&cfg)?;
        Ok((cfg, profile))
    }

    pub async fn build_gateway_client(&self) -> Result<GatewayClient, DaemonError> {
        let (cfg, profile) = self.active_profile().await?;
        let client = GatewayClient::new(GatewayClientConfig {
            transport: profile.transport,
            auth_token: cfg.gateway_auth_token,
            timeout: Duration::from_secs(cfg.timeout_secs.max(1)),
            max_response_bytes: cfg.max_response_bytes,
            allow_loopback_target: self.allow_loopback_target,
        })?;
        Ok(client)
    }
}

pub fn select_profile(cfg: &CoreConfig) -> Result<MasterDnsProfile, DaemonError> {
    if let Some(id) = cfg.selected_profile_id.as_deref() {
        if let Some(found) = cfg.profiles.iter().find(|p| p.id == id) {
            return Ok(found.clone());
        }
        return Err(DaemonError::Config(format!(
            "selected profile '{id}' not found"
        )));
    }
    cfg.profiles
        .first()
        .cloned()
        .ok_or_else(|| DaemonError::Config("no profile configured".into()))
}
