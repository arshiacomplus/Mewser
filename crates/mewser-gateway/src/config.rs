use std::env;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use thiserror::Error;

pub const DEFAULT_BIND_ADDR: &str = "127.0.0.1:4040";
pub const DEFAULT_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_MAX_HTML_BYTES: usize = 5 * 1024 * 1024;
pub const DEFAULT_MAX_REDIRECTS: usize = 5;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid bind address '{value}': {source}")]
    InvalidBindAddr {
        value: String,
        source: std::net::AddrParseError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchBackend {
    Searxng { base_url: String },
    DuckDuckGoHtml,
}

#[derive(Clone)]
pub struct GatewayConfig {
    pub bind_addr: SocketAddr,
    pub auth_token: Option<String>,
    pub search_backend: SearchBackend,
    pub fetch_timeout: Duration,
    pub max_html_bytes: usize,
    pub max_redirects: usize,
    /// Test-only escape hatch; never populated from environment variables.
    pub allow_loopback_for_testing: bool,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            bind_addr: DEFAULT_BIND_ADDR.parse().expect("valid default bind addr"),
            auth_token: None,
            search_backend: SearchBackend::DuckDuckGoHtml,
            fetch_timeout: DEFAULT_FETCH_TIMEOUT,
            max_html_bytes: DEFAULT_MAX_HTML_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            allow_loopback_for_testing: false,
        }
    }
}

impl fmt::Debug for GatewayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token_debug = self.auth_token.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("GatewayConfig")
            .field("bind_addr", &self.bind_addr)
            .field("auth_token", &token_debug)
            .field("search_backend", &self.search_backend)
            .field("fetch_timeout", &self.fetch_timeout)
            .field("max_html_bytes", &self.max_html_bytes)
            .field("max_redirects", &self.max_redirects)
            .field(
                "allow_loopback_for_testing",
                &self.allow_loopback_for_testing,
            )
            .finish()
    }
}

impl GatewayConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let mut cfg = Self::default();

        if let Ok(raw_bind) = env::var("MEWSER_GATEWAY_BIND") {
            let trimmed = raw_bind.trim();
            if !trimmed.is_empty() {
                cfg.bind_addr = trimmed
                    .parse()
                    .map_err(|source| ConfigError::InvalidBindAddr {
                        value: trimmed.to_string(),
                        source,
                    })?;
            }
        }

        if let Ok(token) = env::var("MEWSER_GATEWAY_AUTH_TOKEN") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                cfg.auth_token = Some(trimmed.to_string());
            }
        }

        if let Ok(searxng) = env::var("MEWSER_SEARXNG_URL") {
            let trimmed = searxng.trim();
            if !trimmed.is_empty() {
                cfg.search_backend = SearchBackend::Searxng {
                    base_url: trimmed.trim_end_matches('/').to_string(),
                };
            }
        }

        Ok(cfg)
    }
}
