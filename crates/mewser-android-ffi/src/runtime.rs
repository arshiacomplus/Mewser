use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use mewser_daemon::{start_daemon, DaemonConfig, DaemonHandle};
use tokio::runtime::{Builder, Runtime};

struct RunningDaemon {
    runtime: Runtime,
    handle: Option<DaemonHandle>,
    auth_url: String,
}

static DAEMON_SLOT: OnceLock<Mutex<Option<RunningDaemon>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<RunningDaemon>> {
    DAEMON_SLOT.get_or_init(|| Mutex::new(None))
}

/// Starts the embedded localhost daemon on a dedicated Tokio runtime.
///
/// Idempotent: if the daemon is already running, returns its existing auth URL.
pub fn start_embedded_daemon(
    bind_addr: &str,
    config_path: PathBuf,
    masterdns_binary: Option<PathBuf>,
) -> Result<String, String> {
    let mut guard = slot()
        .lock()
        .map_err(|_| "daemon state mutex poisoned".to_string())?;

    if let Some(running) = guard.as_ref() {
        return Ok(running.auth_url.clone());
    }

    let addr: SocketAddr = bind_addr
        .parse()
        .map_err(|e| format!("invalid bind address '{bind_addr}': {e}"))?;
    ensure_parent_dir(&config_path)?;

    let runtime = Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to create Tokio runtime: {e}"))?;

    let handle = runtime
        .block_on(start_daemon(DaemonConfig {
            bind_addr: addr,
            config_path,
            masterdns_binary,
            allow_loopback_target: false,
        }))
        .map_err(|e| e.to_string())?;

    let auth_url = handle.auth_url();
    *guard = Some(RunningDaemon {
        runtime,
        handle: Some(handle),
        auth_url: auth_url.clone(),
    });
    Ok(auth_url)
}

pub fn current_auth_url() -> Option<String> {
    let guard = slot().lock().ok()?;
    guard.as_ref().map(|r| r.auth_url.clone())
}

pub fn mint_auth_url() -> Option<String> {
    let mut guard = slot().lock().ok()?;
    let running = guard.as_mut()?;
    let handle = running.handle.as_ref()?;
    let url = handle.mint_auth_url();
    running.auth_url = url.clone();
    Some(url)
}

pub fn is_running() -> bool {
    slot().lock().map(|g| g.is_some()).unwrap_or(false)
}

pub fn stop_embedded_daemon() -> Result<(), String> {
    let running = {
        let mut guard = slot()
            .lock()
            .map_err(|_| "daemon state mutex poisoned".to_string())?;
        guard.take()
    };

    if let Some(mut running) = running {
        if let Some(handle) = running.handle.take() {
            running.runtime.block_on(handle.shutdown());
        }
        drop(running);
    }
    Ok(())
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create config directory: {e}"))?;
        }
    }
    Ok(())
}
