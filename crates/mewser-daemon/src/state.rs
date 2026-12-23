use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mewser_core::{
    BookmarkStore, ConnectionBackend, CoreConfig, CoreError, GatewayClient, MasterDnsController,
    Profile,
};
use tokio::sync::RwLock;

use crate::auth::AuthState;
use crate::error::DaemonError;
use crate::routes_bookmarks::ArticleCache;
use crate::routes_scanner::ScannerState;
use crate::routes_stats::StatsState;

pub struct DaemonState {
    pub config: RwLock<CoreConfig>,
    pub config_path: PathBuf,
    pub masterdns_binary: Option<PathBuf>,
    pub controller: Arc<MasterDnsController>,
    pub scanner: Arc<ScannerState>,
    pub stats: Arc<StatsState>,
    pub bookmarks: BookmarkStore,
    pub article_cache: Arc<ArticleCache>,
    pub allow_loopback_target: bool,
    pub auth: Arc<AuthState>,
}

impl DaemonState {
    pub async fn active_profile(&self) -> Result<(CoreConfig, Profile), DaemonError> {
        let cfg = self.config.read().await.clone();
        let profile = select_profile(&cfg)?;
        Ok((cfg, profile))
    }

    pub fn build_gateway_client_for(
        &self,
        cfg: &CoreConfig,
        profile: &Profile,
    ) -> Result<GatewayClient, DaemonError> {
        let client = GatewayClient::from_profile(
            profile,
            cfg.gateway_auth_token.as_deref(),
            Duration::from_secs(cfg.timeout_secs.max(1)),
            cfg.max_response_bytes,
            self.allow_loopback_target,
        )?;
        Ok(client)
    }

    pub async fn build_gateway_client(&self) -> Result<GatewayClient, DaemonError> {
        let (cfg, profile) = self.active_profile().await?;
        self.build_gateway_client_for(&cfg, &profile)
    }

    /// Executes a gateway operation against the active profile and, when `auto_failover`
    /// is enabled, retries transport/5xx failures across remaining direct/custom_proxy profiles.
    pub async fn execute_with_failover<T, F, Fut>(&self, op: F) -> Result<T, DaemonError>
    where
        F: Fn(GatewayClient) -> Fut,
        Fut: Future<Output = Result<T, CoreError>>,
    {
        let (cfg, active) = self.active_profile().await?;
        let primary_client = self.build_gateway_client_for(&cfg, &active)?;
        let primary_err = match op(primary_client).await {
            Ok(val) => return Ok(val),
            Err(err) => err,
        };

        if !cfg.auto_failover || !is_failover_eligible(&primary_err) {
            return Err(DaemonError::Core(primary_err));
        }

        let mut last_err = primary_err;
        for candidate in cfg.profiles.iter().filter(|p| {
            p.id != active.id
                && matches!(
                    p.backend,
                    ConnectionBackend::CustomProxy { .. } | ConnectionBackend::Direct { .. }
                )
        }) {
            let client = match self.build_gateway_client_for(&cfg, candidate) {
                Ok(c) => c,
                Err(_) => continue,
            };
            self.controller.emit_log(format!(
                "Failover: trying fallback profile '{}' ({}) after error on '{}'",
                candidate.name,
                candidate.backend_kind(),
                active.name
            ));
            match op(client).await {
                Ok(val) => {
                    self.controller.emit_log(format!(
                        "Failover: succeeded using profile '{}'",
                        candidate.name
                    ));
                    return Ok(val);
                }
                Err(err) => {
                    last_err = err;
                }
            }
        }

        Err(DaemonError::Core(last_err))
    }
}

fn is_failover_eligible(err: &CoreError) -> bool {
    match err {
        CoreError::Tunnel(_) => true,
        CoreError::Gateway { status, .. } => *status >= 500,
        _ => false,
    }
}

pub fn select_profile(cfg: &CoreConfig) -> Result<Profile, DaemonError> {
    if let Some(id) = cfg.active_profile_id.as_deref() {
        if let Some(found) = cfg.profiles.iter().find(|p| p.id == id) {
            return Ok(found.clone());
        }
        return Err(DaemonError::Config(format!(
            "active profile '{id}' not found"
        )));
    }
    cfg.profiles
        .first()
        .cloned()
        .ok_or_else(|| DaemonError::Config("no profile configured".into()))
}
