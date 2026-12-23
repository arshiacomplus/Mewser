use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::middleware;
use axum::routing::{delete, get, post};
use axum::Router;
use mewser_core::{load_config, BookmarkStore, CoreConfig, CoreError, MasterDnsController};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, RwLock};
use tokio::task::JoinHandle;

use crate::auth::{auth_handler, security_middleware, AuthState};
use crate::error::DaemonError;
use crate::routes_api::{
    connect_handler, disconnect_handler, events_handler, get_config_handler, post_config_handler,
    status_handler,
};
use crate::routes_bookmarks::{
    delete_bookmark_handler, list_bookmarks_handler, read_bookmark_handler, save_bookmark_handler,
    ArticleCache,
};
use crate::routes_pages::{
    asset_handler, go_handler, home_handler, image_handler, read_handler, search_handler,
    settings_handler,
};
use crate::routes_profiles::{
    delete_profile_handler, export_uri_handler, import_uri_handler, list_profiles_handler,
    select_profile_handler, upsert_profile_handler,
};
use crate::routes_scanner::{
    cancel_scan_handler, scan_status_handler, start_scan_handler, ScannerState,
};
use crate::routes_stats::{stats_handler, StatsState};
use crate::state::DaemonState;

pub const DEFAULT_DAEMON_BIND: &str = "127.0.0.1:4041";

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub bind_addr: SocketAddr,
    pub config_path: PathBuf,
    pub masterdns_binary: Option<PathBuf>,
    pub allow_loopback_target: bool,
}

impl DaemonConfig {
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            bind_addr: DEFAULT_DAEMON_BIND
                .parse()
                .expect("valid default daemon bind"),
            config_path,
            masterdns_binary: None,
            allow_loopback_target: false,
        }
    }
}

pub struct DaemonHandle {
    bound_addr: SocketAddr,
    bootstrap_token: String,
    auth: Arc<AuthState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: JoinHandle<()>,
    controller: Arc<MasterDnsController>,
}

impl DaemonHandle {
    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    pub fn auth_url(&self) -> String {
        format!("http://{}/auth?t={}", self.bound_addr, self.bootstrap_token)
    }

    pub fn mint_auth_url(&self) -> String {
        let token = self.auth.mint_bootstrap_token();
        format!("http://{}/auth?t={}", self.bound_addr, token)
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.server_task.await;
        let _ = self.controller.stop().await;
    }
}

pub async fn start_daemon(config: DaemonConfig) -> Result<DaemonHandle, DaemonError> {
    if !config.bind_addr.ip().is_loopback() {
        return Err(DaemonError::NonLoopbackBind(config.bind_addr.to_string()));
    }

    let core_config = load_or_default_config(&config.config_path)?;
    let listener = TcpListener::bind(config.bind_addr)
        .await
        .map_err(|e| DaemonError::Io(e.to_string()))?;
    let bound_addr = listener
        .local_addr()
        .map_err(|e| DaemonError::Io(e.to_string()))?;

    let auth = Arc::new(AuthState::new(bound_addr.port()));
    let bootstrap_token = auth.bootstrap_token().unwrap_or_default();
    let controller = Arc::new(MasterDnsController::new());
    let scanner = Arc::new(ScannerState::new());
    let stats = Arc::new(StatsState::new());
    let bookmarks_dir = config
        .config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("bookmarks");
    let bookmarks = BookmarkStore::new(bookmarks_dir);
    let article_cache = Arc::new(ArticleCache::new());

    let state = Arc::new(DaemonState {
        config: RwLock::new(core_config),
        config_path: config.config_path,
        masterdns_binary: config.masterdns_binary,
        controller: Arc::clone(&controller),
        scanner,
        stats,
        bookmarks,
        article_cache,
        allow_loopback_target: config.allow_loopback_target,
        auth: Arc::clone(&auth),
    });

    let app = Router::new()
        .route("/auth", get(auth_handler))
        .route("/", get(home_handler))
        .route("/go", get(go_handler))
        .route("/search", get(search_handler))
        .route("/read", get(read_handler))
        .route("/bookmarks/{id}", get(read_bookmark_handler))
        .route("/settings", get(settings_handler))
        .route("/assets/{*path}", get(asset_handler))
        .route("/api/status", get(status_handler))
        .route("/api/image", get(image_handler))
        .route("/api/stats", get(stats_handler))
        .route(
            "/api/bookmarks",
            get(list_bookmarks_handler).post(save_bookmark_handler),
        )
        .route("/api/bookmarks/{id}", delete(delete_bookmark_handler))
        .route(
            "/api/config",
            get(get_config_handler).post(post_config_handler),
        )
        .route(
            "/api/profiles",
            get(list_profiles_handler).post(upsert_profile_handler),
        )
        .route("/api/profiles/select", post(select_profile_handler))
        .route("/api/profiles/{id}", delete(delete_profile_handler))
        .route("/api/profile/import-uri", post(import_uri_handler))
        .route("/api/profile/export-uri", get(export_uri_handler))
        .route("/api/resolvers/scan", post(start_scan_handler))
        .route("/api/resolvers/scan/cancel", post(cancel_scan_handler))
        .route("/api/resolvers/scan/status", get(scan_status_handler))
        .route("/api/tunnel/connect", post(connect_handler))
        .route("/api/tunnel/disconnect", post(disconnect_handler))
        .route("/api/events", get(events_handler))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            security_middleware,
        ))
        .with_state(state);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    Ok(DaemonHandle {
        bound_addr,
        bootstrap_token,
        auth,
        shutdown_tx: Some(shutdown_tx),
        server_task,
        controller,
    })
}

fn load_or_default_config(path: &std::path::Path) -> Result<CoreConfig, DaemonError> {
    match std::fs::metadata(path) {
        Ok(_) => load_config(path).map_err(DaemonError::Core),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(CoreConfig::default()),
        Err(err) => Err(DaemonError::Core(CoreError::Io(err.to_string()))),
    }
}
