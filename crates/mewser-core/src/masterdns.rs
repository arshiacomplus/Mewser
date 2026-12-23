use std::process::Stdio;
use std::time::Duration;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, watch, Mutex};
use tokio::task::JoinHandle;
use tokio::time::{sleep, Instant};

use crate::config::{MasterDnsProfile, TunnelTransport};
use crate::error::CoreError;
use crate::masterdns_config::{profile_listen_endpoint, write_client_config_dir, TempConfigDir};
use crate::security::redact_secrets;

const LOG_CHANNEL_CAPACITY: usize = 256;
const READY_PROBE_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum TunnelState {
    Disconnected,
    Starting,
    Connected { endpoint: SocketAddr },
    ConnectedExternal { label: String },
    Stopping,
    Failed(String),
}

#[derive(Clone)]
pub struct MasterDnsLaunchSpec {
    pub binary_path: PathBuf,
    pub args: Vec<String>,
    pub listen_endpoint: SocketAddr,
    pub ready_timeout: Duration,
    pub secrets_to_redact: Vec<String>,
}

impl std::fmt::Debug for MasterDnsLaunchSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterDnsLaunchSpec")
            .field("binary_path", &self.binary_path)
            .field("args_len", &self.args.len())
            .field("listen_endpoint", &self.listen_endpoint)
            .field("ready_timeout", &self.ready_timeout)
            .field("secrets_to_redact_len", &self.secrets_to_redact.len())
            .finish()
    }
}

struct ChildHandle {
    child: Child,
    log_tasks: Vec<JoinHandle<()>>,
    _temp_config: Option<TempConfigDir>,
}

pub struct MasterDnsController {
    state_tx: watch::Sender<TunnelState>,
    logs_tx: broadcast::Sender<String>,
    child: Mutex<Option<ChildHandle>>,
}

impl Default for MasterDnsController {
    fn default() -> Self {
        Self::new()
    }
}

impl MasterDnsController {
    pub fn new() -> Self {
        let (state_tx, _) = watch::channel(TunnelState::Disconnected);
        let (logs_tx, _) = broadcast::channel(LOG_CHANNEL_CAPACITY);
        Self {
            state_tx,
            logs_tx,
            child: Mutex::new(None),
        }
    }

    pub fn subscribe_state(&self) -> watch::Receiver<TunnelState> {
        self.state_tx.subscribe()
    }

    pub fn current_state(&self) -> TunnelState {
        self.state_tx.borrow().clone()
    }

    pub fn subscribe_logs(&self) -> broadcast::Receiver<String> {
        self.logs_tx.subscribe()
    }

    pub fn emit_log(&self, line: String) {
        let _ = self.logs_tx.send(line);
    }

    pub fn set_external_state(&self, state: TunnelState) {
        self.set_state(state);
    }

    pub async fn start_profile(
        &self,
        binary_path: PathBuf,
        profile: &MasterDnsProfile,
        ready_timeout: Duration,
        extra_secrets: &[String],
        runtime_dir: Option<&Path>,
    ) -> Result<SocketAddr, CoreError> {
        let temp_config = write_client_config_dir(profile, runtime_dir)?;
        let listen_endpoint = profile_listen_endpoint(profile);

        let mut args = vec![
            "-config".to_string(),
            temp_config.config_path.to_string_lossy().into_owned(),
            "-resolvers".to_string(),
            temp_config.resolvers_path.to_string_lossy().into_owned(),
        ];
        args.extend(profile.extra_args.iter().cloned());

        let mut secrets_to_redact = extra_secrets.to_vec();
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

        let spec = MasterDnsLaunchSpec {
            binary_path,
            args,
            listen_endpoint,
            ready_timeout,
            secrets_to_redact,
        };
        self.start_inner(spec, Some(temp_config)).await
    }

    pub async fn start(&self, spec: MasterDnsLaunchSpec) -> Result<SocketAddr, CoreError> {
        self.start_inner(spec, None).await
    }

    async fn start_inner(
        &self,
        spec: MasterDnsLaunchSpec,
        temp_config: Option<TempConfigDir>,
    ) -> Result<SocketAddr, CoreError> {
        let mut guard = self.child.lock().await;
        if let Some(existing) = guard.as_mut() {
            if matches!(existing.child.try_wait(), Ok(None)) {
                return Err(CoreError::Tunnel("tunnel is already running".into()));
            }
            if let Some(stale) = guard.take() {
                cleanup_log_tasks(stale.log_tasks).await;
            }
        }

        self.set_state(TunnelState::Starting);

        let mut cmd = Command::new(&spec.binary_path);
        cmd.args(&spec.args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                let msg = redact_secrets(
                    &format!("failed to spawn tunnel binary: {err}"),
                    &spec.secrets_to_redact,
                );
                self.set_state(TunnelState::Failed(msg.clone()));
                return Err(CoreError::Tunnel(msg));
            }
        };

        let mut log_tasks = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            log_tasks.push(spawn_log_pump(
                stdout,
                self.logs_tx.clone(),
                spec.secrets_to_redact.clone(),
            ));
        }
        if let Some(stderr) = child.stderr.take() {
            log_tasks.push(spawn_log_pump(
                stderr,
                self.logs_tx.clone(),
                spec.secrets_to_redact.clone(),
            ));
        }

        match wait_until_ready(&mut child, spec.listen_endpoint, spec.ready_timeout).await {
            Ok(()) => {
                *guard = Some(ChildHandle {
                    child,
                    log_tasks,
                    _temp_config: temp_config,
                });
                self.set_state(TunnelState::Connected {
                    endpoint: spec.listen_endpoint,
                });
                Ok(spec.listen_endpoint)
            }
            Err(msg) => {
                let _ = child.kill().await;
                cleanup_log_tasks(log_tasks).await;
                drop(temp_config);
                let redacted = redact_secrets(&msg, &spec.secrets_to_redact);
                self.set_state(TunnelState::Failed(redacted.clone()));
                Err(CoreError::Tunnel(redacted))
            }
        }
    }

    pub async fn stop(&self) -> Result<(), CoreError> {
        let mut guard = self.child.lock().await;
        if let Some(mut handle) = guard.take() {
            self.set_state(TunnelState::Stopping);
            if matches!(handle.child.try_wait(), Ok(None)) {
                handle
                    .child
                    .kill()
                    .await
                    .map_err(|e| CoreError::Tunnel(format!("failed to stop tunnel: {e}")))?;
            }
            cleanup_log_tasks(handle.log_tasks).await;
        }
        self.set_state(TunnelState::Disconnected);
        Ok(())
    }

    fn set_state(&self, state: TunnelState) {
        self.state_tx.send_replace(state);
    }
}

fn spawn_log_pump<R>(
    stream: R,
    logs_tx: broadcast::Sender<String>,
    secrets: Vec<String>,
) -> JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let safe = redact_secrets(&line, &secrets);
            let _ = logs_tx.send(safe);
        }
    })
}

async fn cleanup_log_tasks(log_tasks: Vec<JoinHandle<()>>) {
    for mut task in log_tasks {
        if tokio::time::timeout(Duration::from_millis(100), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
}

async fn wait_until_ready(
    child: &mut Child,
    endpoint: SocketAddr,
    ready_timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + ready_timeout;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("failed to poll tunnel process: {e}"))?
        {
            return Err(format!("tunnel process exited before ready ({status})"));
        }

        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for tunnel endpoint {endpoint} after {ready_timeout:?}"
            ));
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Ok(Ok(_stream)) = tokio::time::timeout(remaining, TcpStream::connect(endpoint)).await
        {
            return Ok(());
        }

        sleep(READY_PROBE_INTERVAL.min(remaining)).await;
    }
}
