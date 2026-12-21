use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

const DEFAULT_TIMEOUT_SECS: u64 = 30;
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

const fn default_max_response_bytes() -> usize {
    mewser_proto::DEFAULT_MAX_DECOMPRESSED_BYTES
}

const fn default_encryption_method() -> u8 {
    1
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Socks5Auth {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for Socks5Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Socks5Auth")
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TunnelTransport {
    Socks5 {
        proxy_addr: SocketAddr,
        #[serde(default)]
        auth: Option<Socks5Auth>,
        gateway_endpoint: String,
    },
    FixedTcp {
        endpoint: SocketAddr,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterDnsProfile {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub resolvers: Vec<String>,
    #[serde(default = "default_encryption_method")]
    pub encryption_method: u8,
    pub encryption_key: String,
    pub transport: TunnelTransport,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl fmt::Debug for MasterDnsProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterDnsProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("resolvers", &self.resolvers)
            .field("encryption_method", &self.encryption_method)
            .field("encryption_key", &"[REDACTED]")
            .field("transport", &self.transport)
            .field("extra_args", &self.extra_args)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreConfig {
    #[serde(default)]
    pub selected_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<MasterDnsProfile>,
    #[serde(default)]
    pub gateway_auth_token: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_response_bytes")]
    pub max_response_bytes: usize,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            selected_profile_id: None,
            profiles: Vec::new(),
            gateway_auth_token: None,
            timeout_secs: default_timeout_secs(),
            max_response_bytes: default_max_response_bytes(),
        }
    }
}

impl fmt::Debug for CoreConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token_debug = self.gateway_auth_token.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("CoreConfig")
            .field("selected_profile_id", &self.selected_profile_id)
            .field("profiles", &self.profiles)
            .field("gateway_auth_token", &token_debug)
            .field("timeout_secs", &self.timeout_secs)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

pub fn load_config(path: &Path) -> Result<CoreConfig, CoreError> {
    let content = fs::read_to_string(path).map_err(|e| CoreError::Io(e.to_string()))?;
    serde_json::from_str(&content).map_err(|e| CoreError::Config(e.to_string()))
}

pub fn save_config(path: &Path, cfg: &CoreConfig) -> Result<(), CoreError> {
    let data = serde_json::to_vec_pretty(cfg).map_err(|e| CoreError::Config(e.to_string()))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(|e| CoreError::Io(e.to_string()))?;

    let tmp_path = temp_config_path(path, parent);
    let write_res = write_private_file(&tmp_path, &data);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(err.to_string()));
    }

    Ok(())
}

fn temp_config_path(path: &Path, parent: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.json".into());
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq))
}

fn write_private_file(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file: File = opts.open(path).map_err(|e| CoreError::Io(e.to_string()))?;
    file.write_all(data)
        .map_err(|e| CoreError::Io(e.to_string()))?;
    file.sync_all().map_err(|e| CoreError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(path, perms).map_err(|e| CoreError::Io(e.to_string()))?;
    }
    Ok(())
}
