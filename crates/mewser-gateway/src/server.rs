use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::header::{ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mewser_proto::{
    clamp_image_max_width, clamp_image_quality, encode_zstd_json, ApiError, ErrorCode,
    ExtractRequest, HealthResponse, ImageRequest, SearchRequest, CONTENT_ENCODING_ZSTD,
    DEFAULT_ZSTD_LEVEL,
};
use reqwest::Client;
use serde::Serialize;

use crate::config::GatewayConfig;
use crate::extractor::extract_page;
use crate::fetcher::{build_http_client, fetch_bytes, fetch_html};
use crate::image_proxy::{transcode_to_jpeg, IMAGE_FETCH_TIMEOUT, MAX_IMAGE_RAW_BYTES};
use crate::search::run_search;

struct AppState {
    config: GatewayConfig,
    client: Client,
}

pub fn build_router(config: GatewayConfig) -> Router {
    let client = build_http_client(config.fetch_timeout);
    let state = Arc::new(AppState { config, client });

    Router::new()
        .route("/health", get(health_handler))
        .route("/extract", post(extract_handler))
        .route("/search", post(search_handler))
        .route("/image", get(image_handler))
        .with_state(state)
}

async fn health_handler(headers: HeaderMap) -> Response {
    let payload = HealthResponse {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    encode_response(StatusCode::OK, wants_zstd(&headers), &payload)
}

async fn extract_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ExtractRequest>,
) -> Response {
    let zstd = wants_zstd(&headers);
    if let Err(err) = check_auth(&state.config, &headers) {
        return encode_api_error(zstd, err);
    }

    let fetched = match fetch_html(
        &state.client,
        &req.url,
        state.config.max_html_bytes,
        state.config.max_redirects,
        state.config.allow_loopback_for_testing,
    )
    .await
    {
        Ok(res) => res,
        Err(err) => return encode_api_error(zstd, err),
    };

    let page = extract_page(&fetched.html, &fetched.final_url, req.max_chars);
    encode_response(StatusCode::OK, zstd, &page)
}

async fn search_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SearchRequest>,
) -> Response {
    let zstd = wants_zstd(&headers);
    if let Err(err) = check_auth(&state.config, &headers) {
        return encode_api_error(zstd, err);
    }

    match run_search(&state.client, &state.config.search_backend, &req).await {
        Ok(resp) => encode_response(StatusCode::OK, zstd, &resp),
        Err(err) => encode_api_error(zstd, err),
    }
}

async fn image_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(req): Query<ImageRequest>,
) -> Response {
    let zstd = wants_zstd(&headers);
    if let Err(err) = check_auth(&state.config, &headers) {
        return encode_api_error(zstd, err);
    }

    let trimmed = req.url.trim();
    if trimmed.is_empty() {
        return encode_api_error(
            zstd,
            ApiError {
                code: ErrorCode::InvalidUrl,
                message: "image url cannot be empty".into(),
            },
        );
    }

    let max_width = clamp_image_max_width(req.max_width);
    let quality = clamp_image_quality(req.quality);

    let fetched = match fetch_bytes(
        &state.client,
        trimmed,
        MAX_IMAGE_RAW_BYTES,
        state.config.max_redirects,
        state.config.allow_loopback_for_testing,
        Some(IMAGE_FETCH_TIMEOUT),
    )
    .await
    {
        Ok(res) => res,
        Err(err) => return encode_api_error(zstd, err),
    };

    let original_bytes = fetched.bytes.len();
    let jpeg = match tokio::task::spawn_blocking(move || {
        transcode_to_jpeg(&fetched.bytes, max_width, quality)
    })
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => return encode_api_error(zstd, err),
        Err(_) => {
            return encode_api_error(
                zstd,
                ApiError {
                    code: ErrorCode::Internal,
                    message: "image transcoding task failed".into(),
                },
            );
        }
    };

    let compressed_bytes = jpeg.len();
    let mut resp = (StatusCode::OK, jpeg).into_response();
    let hdrs = resp.headers_mut();
    hdrs.insert(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    if let Ok(v) = HeaderValue::from_str(&original_bytes.to_string()) {
        hdrs.insert("x-original-bytes", v);
    }
    if let Ok(v) = HeaderValue::from_str(&compressed_bytes.to_string()) {
        hdrs.insert("x-compressed-bytes", v);
    }
    resp
}

fn check_auth(config: &GatewayConfig, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(expected) = config.auth_token.as_deref() else {
        return Ok(());
    };
    let provided = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(extract_bearer_token)
        .ok_or_else(unauthorized)?;

    if ct_eq(expected.as_bytes(), provided.as_bytes()) {
        Ok(())
    } else {
        Err(unauthorized())
    }
}

fn extract_bearer_token(header: &str) -> Option<&str> {
    let (scheme, token) = header.trim().split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let trimmed = token.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    } else {
        None
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(ba ^ bb);
    }
    diff == 0
}

fn unauthorized() -> ApiError {
    ApiError {
        code: ErrorCode::Unauthorized,
        message: "missing or invalid bearer token".into(),
    }
}

fn wants_zstd(headers: &HeaderMap) -> bool {
    headers
        .get(ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',').any(|part| {
                let mut segs = part.split(';');
                let enc = segs.next().unwrap_or("").trim();
                if !enc.eq_ignore_ascii_case(CONTENT_ENCODING_ZSTD) {
                    return false;
                }
                for param in segs {
                    if let Some((k, v)) = param.split_once('=') {
                        if k.trim().eq_ignore_ascii_case("q")
                            && v.trim().parse::<f32>().is_ok_and(|q| q <= 0.0)
                        {
                            return false;
                        }
                    }
                }
                true
            })
        })
}

fn encode_api_error(zstd: bool, err: ApiError) -> Response {
    let status = match err.code {
        ErrorCode::InvalidUrl => StatusCode::BAD_REQUEST,
        ErrorCode::SsrfBlocked => StatusCode::FORBIDDEN,
        ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
        ErrorCode::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        ErrorCode::UpstreamFailed | ErrorCode::SearchFailed => StatusCode::BAD_GATEWAY,
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    encode_response(status, zstd, &err)
}

fn encode_response<T: Serialize>(status: StatusCode, zstd: bool, value: &T) -> Response {
    if zstd {
        if let Ok(compressed) = encode_zstd_json(value, DEFAULT_ZSTD_LEVEL) {
            let mut resp = (status, compressed).into_response();
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            resp.headers_mut().insert(
                CONTENT_ENCODING,
                HeaderValue::from_static(CONTENT_ENCODING_ZSTD),
            );
            return resp;
        }
    }

    match serde_json::to_vec(value) {
        Ok(json) => {
            let mut resp = (status, json).into_response();
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            resp
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            r#"{"code":"internal","message":"serialization failed"}"#,
        )
            .into_response(),
    }
}
