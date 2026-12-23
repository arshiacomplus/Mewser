use std::fmt;
use std::io::Read;
use std::time::{Duration, Instant};

use mewser_proto::{
    ApiError, ExtractRequest, ExtractedPage, HealthResponse, ProtoError, SearchRequest,
    SearchResponse, CONTENT_ENCODING_ZSTD,
};
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::{Client, Proxy, RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

/// Transfer and latency metrics captured for a single gateway request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FetchMetrics {
    pub wire_bytes: u64,
    pub raw_bytes: u64,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct FetchedImage {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub original_bytes: u64,
    pub metrics: FetchMetrics,
}

use crate::config::{ConnectionBackend, Profile, TunnelTransport};
use crate::error::CoreError;
use crate::security::{redact_secrets, validate_target_url};

pub struct GatewayClientConfig {
    pub transport: TunnelTransport,
    pub auth_token: Option<String>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
    pub allow_loopback_target: bool,
}

impl fmt::Debug for GatewayClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token_debug = self.auth_token.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("GatewayClientConfig")
            .field("transport", &self.transport)
            .field("auth_token", &token_debug)
            .field("timeout", &self.timeout)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("allow_loopback_target", &self.allow_loopback_target)
            .finish()
    }
}

pub struct GatewayClient {
    client: Client,
    base_url: String,
    auth_token: Option<String>,
    max_response_bytes: usize,
    allow_loopback_target: bool,
    secrets: Vec<String>,
}

impl fmt::Debug for GatewayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token_debug = self.auth_token.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("GatewayClient")
            .field("base_url", &self.base_url)
            .field("auth_token", &token_debug)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("allow_loopback_target", &self.allow_loopback_target)
            .finish()
    }
}

impl GatewayClient {
    pub fn new(config: GatewayClientConfig) -> Result<Self, CoreError> {
        let (builder, base_url, secrets) =
            configure_tunnel_transport(config.transport, config.auth_token.as_deref())?;
        Self::finish(
            builder,
            base_url,
            config.auth_token,
            config.timeout,
            config.max_response_bytes,
            config.allow_loopback_target,
            secrets,
        )
    }

    pub fn from_profile(
        profile: &Profile,
        fallback_auth_token: Option<&str>,
        timeout: Duration,
        max_response_bytes: usize,
        allow_loopback_target: bool,
    ) -> Result<Self, CoreError> {
        let auth_token = profile.effective_auth_token(fallback_auth_token);
        let (builder, base_url, secrets) = match &profile.backend {
            ConnectionBackend::MasterDns { transport, .. } => {
                configure_tunnel_transport(transport.clone(), auth_token.as_deref())?
            }
            ConnectionBackend::CustomProxy {
                proxy_url,
                gateway_endpoint,
            } => {
                let mut secrets = push_token(Vec::new(), auth_token.as_deref());
                let parsed_proxy = validate_proxy_url(proxy_url)?;
                if let Some(pass) = parsed_proxy.password() {
                    if !pass.is_empty() {
                        secrets.push(pass.to_string());
                    }
                }
                let base_url = normalize_gateway_url(gateway_endpoint)?;
                let proxy = Proxy::all(parsed_proxy.as_str()).map_err(|e| {
                    CoreError::Config(redact_secrets(&format!("invalid proxy URL: {e}"), &secrets))
                })?;
                (Client::builder().proxy(proxy), base_url, secrets)
            }
            ConnectionBackend::Direct { gateway_endpoint } => {
                let secrets = push_token(Vec::new(), auth_token.as_deref());
                let base_url = normalize_gateway_url(gateway_endpoint)?;
                (Client::builder().no_proxy(), base_url, secrets)
            }
        };

        Self::finish(
            builder,
            base_url,
            auth_token,
            timeout,
            max_response_bytes,
            allow_loopback_target,
            secrets,
        )
    }

    fn finish(
        builder: reqwest::ClientBuilder,
        base_url: String,
        auth_token: Option<String>,
        timeout: Duration,
        max_response_bytes: usize,
        allow_loopback_target: bool,
        secrets: Vec<String>,
    ) -> Result<Self, CoreError> {
        let client = builder
            .timeout(timeout)
            .build()
            .map_err(|e| CoreError::Tunnel(redact_secrets(&e.to_string(), &secrets)))?;
        Ok(Self {
            client,
            base_url,
            auth_token,
            max_response_bytes,
            allow_loopback_target,
            secrets,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn health(&self) -> Result<HealthResponse, CoreError> {
        let url = format!("{}/health", self.base_url);
        let req = self.apply_headers(self.client.get(url));
        let resp = self.send(req).await?;
        let (health, _) = self.decode_response_with_metrics(resp).await?;
        Ok(health)
    }

    pub async fn extract(&self, req: &ExtractRequest) -> Result<ExtractedPage, CoreError> {
        let (page, _) = self.extract_with_metrics(req).await?;
        Ok(page)
    }

    pub async fn extract_with_metrics(
        &self,
        req: &ExtractRequest,
    ) -> Result<(ExtractedPage, FetchMetrics), CoreError> {
        if !self.allow_loopback_target {
            validate_target_url(&req.url)?;
        }
        let body = serde_json::to_vec(req)
            .map_err(|e| CoreError::Proto(ProtoError::Serialization(e.to_string())))?;
        let url = format!("{}/extract", self.base_url);
        let builder = self
            .apply_headers(self.client.post(url))
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let started = Instant::now();
        let resp = self.send(builder).await?;
        let (page, mut metrics) = self.decode_response_with_metrics(resp).await?;
        metrics.latency_ms = started.elapsed().as_millis() as u64;
        Ok((page, metrics))
    }

    pub async fn search(&self, req: &SearchRequest) -> Result<SearchResponse, CoreError> {
        let (resp, _) = self.search_with_metrics(req).await?;
        Ok(resp)
    }

    pub async fn search_with_metrics(
        &self,
        req: &SearchRequest,
    ) -> Result<(SearchResponse, FetchMetrics), CoreError> {
        let body = serde_json::to_vec(req)
            .map_err(|e| CoreError::Proto(ProtoError::Serialization(e.to_string())))?;
        let url = format!("{}/search", self.base_url);
        let builder = self
            .apply_headers(self.client.post(url))
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let started = Instant::now();
        let resp = self.send(builder).await?;
        let (search, mut metrics) = self.decode_response_with_metrics(resp).await?;
        metrics.latency_ms = started.elapsed().as_millis() as u64;
        Ok((search, metrics))
    }

    pub async fn fetch_image(
        &self,
        url: &str,
        max_width: Option<u32>,
        quality: Option<u8>,
    ) -> Result<FetchedImage, CoreError> {
        if !self.allow_loopback_target {
            validate_target_url(url)?;
        }
        let mut endpoint = Url::parse(&format!("{}/image", self.base_url))
            .map_err(|e| CoreError::Config(format!("invalid gateway URL: {e}")))?;
        {
            let mut pairs = endpoint.query_pairs_mut();
            pairs.append_pair("url", url);
            if let Some(w) = max_width {
                pairs.append_pair("max_width", &w.to_string());
            }
            if let Some(q) = quality {
                pairs.append_pair("quality", &q.to_string());
            }
        }
        let mut builder = self.client.get(endpoint);
        if let Some(token) = &self.auth_token {
            builder = builder.bearer_auth(token);
        }
        let started = Instant::now();
        let mut resp = self.send(builder).await?;
        let status = resp.status();
        let is_zstd = is_zstd_response(&resp);
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("image/jpeg")
            .to_string();
        let original_header = resp
            .headers()
            .get("x-original-bytes")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let bytes = self.read_capped_body(&mut resp).await?;
        let latency_ms = started.elapsed().as_millis() as u64;

        if !status.is_success() {
            let err =
                match decode_body_with_size::<ApiError>(&bytes, is_zstd, self.max_response_bytes) {
                    Ok((api_err, _)) => CoreError::Gateway {
                        status: status.as_u16(),
                        code: Some(api_err.code),
                        message: redact_secrets(&api_err.message, &self.secrets),
                    },
                    Err(_) => CoreError::Gateway {
                        status: status.as_u16(),
                        code: None,
                        message: format!("HTTP {}", status.as_u16()),
                    },
                };
            return Err(err);
        }

        let wire_bytes = bytes.len() as u64;
        let original_bytes = original_header.unwrap_or(wire_bytes).max(wire_bytes);
        Ok(FetchedImage {
            bytes,
            content_type,
            original_bytes,
            metrics: FetchMetrics {
                wire_bytes,
                raw_bytes: original_bytes,
                latency_ms,
            },
        })
    }

    fn apply_headers(&self, builder: RequestBuilder) -> RequestBuilder {
        let builder = builder.header(ACCEPT_ENCODING, CONTENT_ENCODING_ZSTD);
        match &self.auth_token {
            Some(token) => builder.bearer_auth(token),
            None => builder,
        }
    }

    async fn send(&self, builder: RequestBuilder) -> Result<Response, CoreError> {
        builder.send().await.map_err(|e| {
            let msg = redact_secrets(&e.without_url().to_string(), &self.secrets);
            CoreError::Tunnel(msg)
        })
    }

    async fn decode_response_with_metrics<T: DeserializeOwned>(
        &self,
        mut resp: Response,
    ) -> Result<(T, FetchMetrics), CoreError> {
        let status = resp.status();
        let is_zstd = is_zstd_response(&resp);
        let bytes = self.read_capped_body(&mut resp).await?;
        let wire_bytes = bytes.len() as u64;

        if !status.is_success() {
            let err =
                match decode_body_with_size::<ApiError>(&bytes, is_zstd, self.max_response_bytes) {
                    Ok((api_err, _)) => CoreError::Gateway {
                        status: status.as_u16(),
                        code: Some(api_err.code),
                        message: redact_secrets(&api_err.message, &self.secrets),
                    },
                    Err(_) => CoreError::Gateway {
                        status: status.as_u16(),
                        code: None,
                        message: format!("HTTP {}", status.as_u16()),
                    },
                };
            return Err(err);
        }

        let (value, raw_bytes) = decode_body_with_size(&bytes, is_zstd, self.max_response_bytes)
            .map_err(CoreError::Proto)?;
        Ok((
            value,
            FetchMetrics {
                wire_bytes,
                raw_bytes,
                latency_ms: 0,
            },
        ))
    }

    async fn read_capped_body(&self, resp: &mut Response) -> Result<Vec<u8>, CoreError> {
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            CoreError::Tunnel(redact_secrets(&e.without_url().to_string(), &self.secrets))
        })? {
            if buf.len().saturating_add(chunk.len()) > self.max_response_bytes {
                return Err(CoreError::Proto(ProtoError::PayloadTooLarge {
                    limit: self.max_response_bytes,
                }));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }
}

fn configure_tunnel_transport(
    transport: TunnelTransport,
    auth_token: Option<&str>,
) -> Result<(reqwest::ClientBuilder, String, Vec<String>), CoreError> {
    let mut secrets = push_token(Vec::new(), auth_token);
    match transport {
        TunnelTransport::Socks5 {
            proxy_addr,
            auth,
            gateway_endpoint,
        } => {
            let base_url = normalize_gateway_url(&gateway_endpoint)?;
            let mut proxy = Proxy::all(format!("socks5h://{proxy_addr}"))
                .map_err(|e| CoreError::Config(format!("invalid SOCKS5 proxy: {e}")))?;
            if let Some(auth) = auth {
                if !auth.password.is_empty() {
                    secrets.push(auth.password.clone());
                }
                proxy = proxy.basic_auth(&auth.username, &auth.password);
            }
            Ok((Client::builder().proxy(proxy), base_url, secrets))
        }
        TunnelTransport::FixedTcp { endpoint } => Ok((
            Client::builder().no_proxy(),
            format!("http://{endpoint}"),
            secrets,
        )),
    }
}

fn push_token(mut secrets: Vec<String>, token: Option<&str>) -> Vec<String> {
    if let Some(tok) = token {
        if !tok.is_empty() {
            secrets.push(tok.to_string());
        }
    }
    secrets
}

fn is_zstd_response(resp: &Response) -> bool {
    resp.headers()
        .get(CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(CONTENT_ENCODING_ZSTD))
}

fn decode_body_with_size<T: DeserializeOwned>(
    bytes: &[u8],
    is_zstd: bool,
    max_bytes: usize,
) -> Result<(T, u64), ProtoError> {
    if is_zstd {
        let decoder = zstd::stream::read::Decoder::new(bytes)
            .map_err(|e| ProtoError::Decompression(e.to_string()))?;
        let mut raw = Vec::new();
        decoder
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut raw)
            .map_err(|e| ProtoError::Decompression(e.to_string()))?;
        if raw.len() > max_bytes {
            return Err(ProtoError::PayloadTooLarge { limit: max_bytes });
        }
        let value =
            serde_json::from_slice(&raw).map_err(|e| ProtoError::Serialization(e.to_string()))?;
        Ok((value, raw.len() as u64))
    } else {
        if bytes.len() > max_bytes {
            return Err(ProtoError::PayloadTooLarge { limit: max_bytes });
        }
        let value =
            serde_json::from_slice(bytes).map_err(|e| ProtoError::Serialization(e.to_string()))?;
        Ok((value, bytes.len() as u64))
    }
}

pub fn normalize_gateway_url(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(CoreError::Config("gateway endpoint is empty".into()));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(CoreError::Config(
            "gateway endpoint must not contain whitespace".into(),
        ));
    }
    let candidate = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        if trimmed.contains("://") {
            return Err(CoreError::Config(
                "gateway endpoint scheme must be http or https".into(),
            ));
        }
        format!("http://{trimmed}")
    };
    let parsed = Url::parse(&candidate)
        .map_err(|_| CoreError::Config("invalid gateway endpoint URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(CoreError::Config(
            "gateway endpoint scheme must be http or https".into(),
        ));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(CoreError::Config("gateway endpoint is missing host".into()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CoreError::Config(
            "gateway endpoint must not contain embedded credentials".into(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(CoreError::Config(
            "gateway endpoint must not contain query or fragment".into(),
        ));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

pub fn validate_proxy_url(raw: &str) -> Result<Url, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Config("proxy URL is empty".into()));
    }
    let parsed =
        Url::parse(trimmed).map_err(|_| CoreError::Config("invalid proxy URL syntax".into()))?;
    if !matches!(parsed.scheme(), "socks5h" | "socks5" | "http" | "https") {
        return Err(CoreError::Config(
            "proxy URL scheme must be socks5h, socks5, http, or https".into(),
        ));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(CoreError::Config("proxy URL is missing host".into()));
    }
    Ok(parsed)
}
