use std::fmt;
use std::time::Duration;

use mewser_proto::{
    decode_zstd_json, ApiError, ExtractRequest, ExtractedPage, HealthResponse, ProtoError,
    SearchRequest, SearchResponse, CONTENT_ENCODING_ZSTD,
};
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::{Client, Proxy, RequestBuilder, Response};
use serde::de::DeserializeOwned;

use crate::config::TunnelTransport;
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
        let mut secrets = Vec::new();
        if let Some(token) = &config.auth_token {
            if !token.is_empty() {
                secrets.push(token.clone());
            }
        }

        let mut builder = Client::builder().timeout(config.timeout);
        let base_url = match config.transport {
            TunnelTransport::Socks5 {
                proxy_addr,
                auth,
                gateway_endpoint,
            } => {
                let endpoint = normalize_gateway_endpoint(&gateway_endpoint)?;
                let mut proxy = Proxy::all(format!("socks5h://{proxy_addr}"))
                    .map_err(|e| CoreError::Config(format!("invalid SOCKS5 proxy: {e}")))?;
                if let Some(auth) = auth {
                    if !auth.password.is_empty() {
                        secrets.push(auth.password.clone());
                    }
                    proxy = proxy.basic_auth(&auth.username, &auth.password);
                }
                builder = builder.proxy(proxy);
                format!("http://{endpoint}")
            }
            TunnelTransport::FixedTcp { endpoint } => {
                builder = builder.no_proxy();
                format!("http://{endpoint}")
            }
        };

        let client = builder
            .build()
            .map_err(|e| CoreError::Tunnel(redact_secrets(&e.to_string(), &secrets)))?;

        Ok(Self {
            client,
            base_url,
            auth_token: config.auth_token,
            max_response_bytes: config.max_response_bytes,
            allow_loopback_target: config.allow_loopback_target,
            secrets,
        })
    }

    pub async fn health(&self) -> Result<HealthResponse, CoreError> {
        let url = format!("{}/health", self.base_url);
        let req = self.apply_headers(self.client.get(url));
        let resp = self.send(req).await?;
        self.decode_response(resp).await
    }

    pub async fn extract(&self, req: &ExtractRequest) -> Result<ExtractedPage, CoreError> {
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
        let resp = self.send(builder).await?;
        self.decode_response(resp).await
    }

    pub async fn search(&self, req: &SearchRequest) -> Result<SearchResponse, CoreError> {
        let body = serde_json::to_vec(req)
            .map_err(|e| CoreError::Proto(ProtoError::Serialization(e.to_string())))?;
        let url = format!("{}/search", self.base_url);
        let builder = self
            .apply_headers(self.client.post(url))
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let resp = self.send(builder).await?;
        self.decode_response(resp).await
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

    async fn decode_response<T: DeserializeOwned>(
        &self,
        mut resp: Response,
    ) -> Result<T, CoreError> {
        let status = resp.status();
        let is_zstd = is_zstd_response(&resp);
        let bytes = self.read_capped_body(&mut resp).await?;

        if !status.is_success() {
            let err = match decode_body::<ApiError>(&bytes, is_zstd, self.max_response_bytes) {
                Ok(api_err) => CoreError::Gateway {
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

        decode_body(&bytes, is_zstd, self.max_response_bytes).map_err(CoreError::Proto)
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

fn is_zstd_response(resp: &Response) -> bool {
    resp.headers()
        .get(CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(CONTENT_ENCODING_ZSTD))
}

fn decode_body<T: DeserializeOwned>(
    bytes: &[u8],
    is_zstd: bool,
    max_bytes: usize,
) -> Result<T, ProtoError> {
    if is_zstd {
        decode_zstd_json(bytes, max_bytes)
    } else {
        if bytes.len() > max_bytes {
            return Err(ProtoError::PayloadTooLarge { limit: max_bytes });
        }
        serde_json::from_slice(bytes).map_err(|e| ProtoError::Serialization(e.to_string()))
    }
}

fn normalize_gateway_endpoint(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(CoreError::Config("gateway endpoint is empty".into()));
    }
    if trimmed.contains("://")
        || trimmed.contains(['/', '?', '#', '@'])
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(CoreError::Config(
            "gateway endpoint must be host:port without scheme, path, or credentials".into(),
        ));
    }
    Ok(trimmed.to_string())
}
