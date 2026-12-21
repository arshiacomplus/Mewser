use std::time::Duration;

use mewser_proto::{ApiError, ErrorCode};
use reqwest::header::{CONTENT_LENGTH, LOCATION, USER_AGENT};
use reqwest::{redirect, Client};
use url::Url;

use crate::ssrf::validate_url_and_resolve;

const GATEWAY_USER_AGENT: &str = "MewserGateway/0.2";

pub struct FetchResult {
    pub final_url: Url,
    pub html: String,
}

pub fn build_http_client(timeout: Duration) -> Client {
    Client::builder()
        .redirect(redirect::Policy::none())
        .timeout(timeout)
        .build()
        .expect("failed to build gateway HTTP client")
}

pub async fn fetch_html(
    client: &Client,
    raw_url: &str,
    max_html_bytes: usize,
    max_redirects: usize,
    allow_loopback: bool,
) -> Result<FetchResult, ApiError> {
    let mut current = raw_url.to_string();

    for hop in 0..=max_redirects {
        // Redirect hops never inherit the test-only loopback allowance so
        // redirect-to-localhost SSRF checks always stay active.
        let allow_hop_loopback = allow_loopback && hop == 0;
        let (url, _addrs) = validate_url_and_resolve(&current, allow_hop_loopback).await?;

        let mut resp = client
            .get(url.clone())
            .header(USER_AGENT, GATEWAY_USER_AGENT)
            .send()
            .await
            .map_err(|e| ApiError {
                code: ErrorCode::UpstreamFailed,
                message: format!("upstream request failed: {}", e.without_url()),
            })?;

        let status = resp.status();
        if status.is_redirection() {
            if hop == max_redirects {
                return Err(ApiError {
                    code: ErrorCode::UpstreamFailed,
                    message: "too many redirects".into(),
                });
            }
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| ApiError {
                    code: ErrorCode::UpstreamFailed,
                    message: "redirect response missing Location header".into(),
                })?;
            let next_url = url.join(location).map_err(|_| ApiError {
                code: ErrorCode::InvalidUrl,
                message: "invalid redirect Location URL".into(),
            })?;
            current = next_url.into();
            continue;
        }

        if !status.is_success() {
            return Err(ApiError {
                code: ErrorCode::UpstreamFailed,
                message: format!("upstream returned HTTP {}", status.as_u16()),
            });
        }

        if let Some(len) = resp
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            if len > max_html_bytes {
                return Err(ApiError {
                    code: ErrorCode::PayloadTooLarge,
                    message: format!("upstream HTML exceeds limit of {max_html_bytes} bytes"),
                });
            }
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| ApiError {
            code: ErrorCode::UpstreamFailed,
            message: format!("failed reading upstream body: {}", e.without_url()),
        })? {
            if buf.len().saturating_add(chunk.len()) > max_html_bytes {
                return Err(ApiError {
                    code: ErrorCode::PayloadTooLarge,
                    message: format!("upstream HTML exceeds limit of {max_html_bytes} bytes"),
                });
            }
            buf.extend_from_slice(&chunk);
        }

        return Ok(FetchResult {
            final_url: url,
            html: String::from_utf8_lossy(&buf).into_owned(),
        });
    }

    Err(ApiError {
        code: ErrorCode::UpstreamFailed,
        message: "too many redirects".into(),
    })
}
