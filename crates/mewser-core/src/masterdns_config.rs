use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::{MasterDnsProfile, TunnelTransport};
use crate::error::CoreError;

static RUN_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempConfigDir {
    dir: PathBuf,
    pub config_path: PathBuf,
    pub resolvers_path: PathBuf,
}

impl TempConfigDir {
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn profile_listen_endpoint(profile: &MasterDnsProfile) -> SocketAddr {
    match &profile.transport {
        TunnelTransport::Socks5 { proxy_addr, .. } => *proxy_addr,
        TunnelTransport::FixedTcp { endpoint } => *endpoint,
    }
}

pub fn generate_client_config_toml(profile: &MasterDnsProfile) -> Result<String, CoreError> {
    let domain = profile.domain.trim();
    if domain.is_empty() {
        return Err(CoreError::Config("profile domain is empty".into()));
    }
    if profile.encryption_method > 5 {
        return Err(CoreError::Config(format!(
            "unsupported encryption_method {} (expected 0..=5)",
            profile.encryption_method
        )));
    }
    if profile.encryption_method != 0 && profile.encryption_key.is_empty() {
        return Err(CoreError::Config(
            "encryption_key is required when encryption_method is not 0".into(),
        ));
    }

    let endpoint = profile_listen_endpoint(profile);
    let mut out = String::new();
    let _ = writeln!(out, r#"DOMAINS = ["{}"]"#, escape_toml(domain));
    let _ = writeln!(
        out,
        "DATA_ENCRYPTION_METHOD = {}",
        profile.encryption_method
    );
    let _ = writeln!(
        out,
        r#"ENCRYPTION_KEY = "{}""#,
        escape_toml(&profile.encryption_key)
    );

    match &profile.transport {
        TunnelTransport::Socks5 { auth, .. } => {
            let _ = writeln!(out, r#"PROTOCOL_TYPE = "SOCKS5""#);
            let _ = writeln!(out, r#"LISTEN_IP = "{}""#, endpoint.ip());
            let _ = writeln!(out, "LISTEN_PORT = {}", endpoint.port());
            if let Some(auth) = auth {
                let _ = writeln!(out, "SOCKS5_AUTH = true");
                let _ = writeln!(out, r#"SOCKS5_USER = "{}""#, escape_toml(&auth.username));
                let _ = writeln!(out, r#"SOCKS5_PASS = "{}""#, escape_toml(&auth.password));
            } else {
                let _ = writeln!(out, "SOCKS5_AUTH = false");
            }
        }
        TunnelTransport::FixedTcp { .. } => {
            let _ = writeln!(out, r#"PROTOCOL_TYPE = "TCP""#);
            let _ = writeln!(out, r#"LISTEN_IP = "{}""#, endpoint.ip());
            let _ = writeln!(out, "LISTEN_PORT = {}", endpoint.port());
        }
    }

    let _ = writeln!(out, "LOCAL_DNS_ENABLED = false");
    let _ = writeln!(out, "LOCAL_DNS_CACHE_PERSIST_TO_FILE = false");
    let _ = writeln!(out, "AUTO_SAVE_RANKED_RESOLVERS = false");
    let _ = writeln!(out, "INTERACTIVE_STATS_ENABLED = false");
    let _ = writeln!(out, "RUNTIME_STATS_INTERVAL_SECONDS = 0.0");
    let _ = writeln!(out, r#"LOG_LEVEL = "INFO""#);
    Ok(out)
}

pub fn generate_resolvers_txt(profile: &MasterDnsProfile) -> Result<String, CoreError> {
    let resolvers: Vec<&str> = profile
        .resolvers
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if resolvers.is_empty() {
        return Err(CoreError::Config(
            "profile must specify at least one resolver".into(),
        ));
    }
    let mut out = resolvers.join("\n");
    out.push('\n');
    Ok(out)
}

pub fn write_client_config_dir(
    profile: &MasterDnsProfile,
    base_temp_dir: Option<&Path>,
) -> Result<TempConfigDir, CoreError> {
    let toml = generate_client_config_toml(profile)?;
    let resolvers = generate_resolvers_txt(profile)?;

    let parent_dir = match base_temp_dir {
        Some(base) => {
            fs::create_dir_all(base).map_err(|e| CoreError::Io(e.to_string()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(base, fs::Permissions::from_mode(0o700))
                    .map_err(|e| CoreError::Io(e.to_string()))?;
            }
            base.to_path_buf()
        }
        None => std::env::temp_dir(),
    };

    let seq = RUN_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = parent_dir.join(format!("mewser-mdns-{}-{seq}", std::process::id()));
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .map_err(|e| CoreError::Io(e.to_string()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| CoreError::Io(e.to_string()))?;
    }

    let config_path = dir.join("client_config.toml");
    let resolvers_path = dir.join("client_resolvers.txt");
    let temp = TempConfigDir {
        dir,
        config_path,
        resolvers_path,
    };

    write_private_file(&temp.config_path, toml.as_bytes())?;
    write_private_file(&temp.resolvers_path, resolvers.as_bytes())?;
    Ok(temp)
}

fn write_private_file(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|e| CoreError::Io(e.to_string()))?;
    file.write_all(data)
        .map_err(|e| CoreError::Io(e.to_string()))?;
    file.sync_all().map_err(|e| CoreError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| CoreError::Io(e.to_string()))?;
    }
    Ok(())
}

fn escape_toml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            _ => out.push(ch),
        }
    }
    out
}
