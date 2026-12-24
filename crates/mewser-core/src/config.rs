use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use url::Url;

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
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectionBackend {
    #[serde(alias = "masterdns")]
    MasterDns {
        domain: String,
        #[serde(default)]
        resolvers: Vec<String>,
        #[serde(default = "default_encryption_method")]
        encryption_method: u8,
        #[serde(default)]
        encryption_key: String,
        transport: TunnelTransport,
        #[serde(default)]
        extra_args: Vec<String>,
    },
    CustomProxy {
        proxy_url: String,
        gateway_endpoint: String,
    },
    Direct {
        gateway_endpoint: String,
    },
}

impl fmt::Debug for ConnectionBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MasterDns {
                domain,
                resolvers,
                encryption_method,
                transport,
                extra_args,
                ..
            } => f
                .debug_struct("MasterDns")
                .field("domain", domain)
                .field("resolvers", resolvers)
                .field("encryption_method", encryption_method)
                .field("encryption_key", &"[REDACTED]")
                .field("transport", transport)
                .field("extra_args", extra_args)
                .finish(),
            Self::CustomProxy {
                proxy_url,
                gateway_endpoint,
            } => f
                .debug_struct("CustomProxy")
                .field("proxy_url", &redact_proxy_url(proxy_url))
                .field("gateway_endpoint", gateway_endpoint)
                .finish(),
            Self::Direct { gateway_endpoint } => f
                .debug_struct("Direct")
                .field("gateway_endpoint", gateway_endpoint)
                .finish(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub backend: ConnectionBackend,
    #[serde(default)]
    pub gateway_auth_token: Option<String>,
}

impl Profile {
    pub fn effective_auth_token(&self, fallback: Option<&str>) -> Option<String> {
        self.gateway_auth_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| fallback.filter(|s| !s.trim().is_empty()))
            .map(|s| s.trim().to_string())
    }

    pub fn as_masterdns(&self) -> Option<MasterDnsProfile> {
        match &self.backend {
            ConnectionBackend::MasterDns {
                domain,
                resolvers,
                encryption_method,
                encryption_key,
                transport,
                extra_args,
            } => Some(MasterDnsProfile {
                id: self.id.clone(),
                name: self.name.clone(),
                domain: domain.clone(),
                resolvers: resolvers.clone(),
                encryption_method: *encryption_method,
                encryption_key: encryption_key.clone(),
                transport: transport.clone(),
                extra_args: extra_args.clone(),
            }),
            ConnectionBackend::CustomProxy { .. } | ConnectionBackend::Direct { .. } => None,
        }
    }

    pub fn backend_kind(&self) -> &'static str {
        match &self.backend {
            ConnectionBackend::MasterDns { .. } => "master_dns",
            ConnectionBackend::CustomProxy { .. } => "custom_proxy",
            ConnectionBackend::Direct { .. } => "direct",
        }
    }
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token_debug = self.gateway_auth_token.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("Profile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("backend", &self.backend)
            .field("gateway_auth_token", &token_debug)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreConfig {
    #[serde(default)]
    pub active_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub auto_failover: bool,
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
            active_profile_id: None,
            profiles: Vec::new(),
            auto_failover: false,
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
            .field("active_profile_id", &self.active_profile_id)
            .field("profiles", &self.profiles)
            .field("auto_failover", &self.auto_failover)
            .field("gateway_auth_token", &token_debug)
            .field("timeout_secs", &self.timeout_secs)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

#[derive(Deserialize)]
struct LegacyCoreConfig {
    #[serde(default)]
    selected_profile_id: Option<String>,
    #[serde(default)]
    profiles: Vec<MasterDnsProfile>,
    #[serde(default)]
    gateway_auth_token: Option<String>,
    #[serde(default = "default_timeout_secs")]
    timeout_secs: u64,
    #[serde(default = "default_max_response_bytes")]
    max_response_bytes: usize,
}

pub fn parse_config(content: &str) -> Result<CoreConfig, CoreError> {
    let raw: serde_json::Value =
        serde_json::from_str(content).map_err(|e| CoreError::Config(e.to_string()))?;

    let is_legacy = raw
        .get("profiles")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| !arr.is_empty() && arr.iter().all(|item| item.get("backend").is_none()))
        || (raw.get("selected_profile_id").is_some() && raw.get("active_profile_id").is_none());

    let mut cfg = if is_legacy {
        let legacy: LegacyCoreConfig =
            serde_json::from_value(raw).map_err(|e| CoreError::Config(e.to_string()))?;
        let token = legacy.gateway_auth_token.clone();
        let profiles = legacy
            .profiles
            .into_iter()
            .map(|p| Profile {
                id: p.id,
                name: p.name,
                backend: ConnectionBackend::MasterDns {
                    domain: p.domain,
                    resolvers: p.resolvers,
                    encryption_method: p.encryption_method,
                    encryption_key: p.encryption_key,
                    transport: p.transport,
                    extra_args: p.extra_args,
                },
                gateway_auth_token: token.clone(),
            })
            .collect();
        CoreConfig {
            active_profile_id: legacy.selected_profile_id,
            profiles,
            auto_failover: false,
            gateway_auth_token: legacy.gateway_auth_token,
            timeout_secs: legacy.timeout_secs.max(1),
            max_response_bytes: legacy.max_response_bytes,
        }
    } else {
        let mut parsed: CoreConfig =
            serde_json::from_value(raw).map_err(|e| CoreError::Config(e.to_string()))?;
        parsed.timeout_secs = parsed.timeout_secs.max(1);
        parsed
    };

    if cfg.active_profile_id.is_none() {
        cfg.active_profile_id = cfg.profiles.first().map(|p| p.id.clone());
    }
    Ok(cfg)
}

pub fn load_config(path: &Path) -> Result<CoreConfig, CoreError> {
    let content = fs::read_to_string(path).map_err(|e| CoreError::Io(e.to_string()))?;
    parse_config(&content)
}

pub fn save_config(path: &Path, cfg: &CoreConfig) -> Result<(), CoreError> {
    let data = serde_json::to_vec_pretty(cfg).map_err(|e| CoreError::Config(e.to_string()))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(|e| CoreError::Io(e.to_string()))?;

    let tmp_path = temp_config_path(path, parent);
    if let Err(err) = write_private_file(&tmp_path, &data) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(err.to_string()));
    }
    Ok(())
}

pub fn redact_proxy_url(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw.trim()) else {
        return "<invalid-proxy-url>".into();
    };
    if url.password().is_some() {
        let _ = url.set_password(Some("[REDACTED]"));
    }
    url.to_string()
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
