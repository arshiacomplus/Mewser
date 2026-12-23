use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use mewser_core::validate_target_url;
use mewser_proto::{ExtractRequest, SearchRequest};
use serde::Deserialize;
use url::{Host, Url};

pub const READER_CSP: &str = "default-src 'self'; img-src 'self' blob: data:; style-src 'self'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'";

use crate::renderer::{
    encode_query_component, get_asset_bytes, get_asset_text, render_error_page, render_reader_page,
    render_search_results,
};
use crate::state::DaemonState;

#[derive(Deserialize)]
pub struct GoQuery {
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub page: Option<u8>,
}

#[derive(Deserialize)]
pub struct ReadQuery {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct ImageQuery {
    pub url: Option<String>,
    pub max_width: Option<u32>,
    pub quality: Option<u8>,
}

pub async fn home_handler() -> Response {
    match get_asset_text("index.html") {
        Some(html) => Html(html).into_response(),
        None => (StatusCode::NOT_FOUND, "missing index.html").into_response(),
    }
}

pub async fn settings_handler() -> Response {
    match get_asset_text("settings.html") {
        Some(html) => Html(html).into_response(),
        None => (StatusCode::NOT_FOUND, "missing settings.html").into_response(),
    }
}

pub async fn go_handler(Query(query): Query<GoQuery>) -> Response {
    let input = query.q.unwrap_or_default();
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return (StatusCode::SEE_OTHER, [(LOCATION, "/")]).into_response();
    }

    let target = if let Some(url) = parse_omnibox_url(trimmed) {
        format!("/read?url={}", encode_query_component(&url))
    } else {
        format!("/search?q={}", encode_query_component(trimmed))
    };
    (StatusCode::SEE_OTHER, [(LOCATION, target)]).into_response()
}

pub async fn search_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let q = query.q.unwrap_or_default();
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return (StatusCode::SEE_OTHER, [(LOCATION, "/")]).into_response();
    }

    let req = SearchRequest {
        query: trimmed.to_string(),
        page: query.page.unwrap_or(1).max(1),
        limit: 10,
    };
    match state
        .execute_with_failover(|client| {
            let req = req.clone();
            async move { client.search_with_metrics(&req).await }
        })
        .await
    {
        Ok((resp, metrics)) => {
            state.stats.record(metrics);
            Html(render_search_results(&resp, trimmed)).into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Html(render_error_page("Search Failed", &err.to_string(), "/")),
        )
            .into_response(),
    }
}

pub async fn read_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<ReadQuery>,
) -> Response {
    let raw_url = query.url.unwrap_or_default();
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Html(render_error_page(
                "Missing URL",
                "Provide a URL to read.",
                "/",
            )),
        )
            .into_response();
    }

    if !state.allow_loopback_target {
        if let Err(err) = validate_target_url(trimmed) {
            return (
                StatusCode::FORBIDDEN,
                Html(render_error_page("Blocked URL", &err.to_string(), "/")),
            )
                .into_response();
        }
    }

    let req = ExtractRequest {
        url: trimmed.to_string(),
        max_chars: None,
    };
    match state
        .execute_with_failover(|client| {
            let req = req.clone();
            async move { client.extract_with_metrics(&req).await }
        })
        .await
    {
        Ok((page, metrics)) => {
            state.stats.record(metrics);
            state.article_cache.insert(page.clone());
            let saved_id = state.bookmarks.find_id_by_url(&page.url).ok().flatten();
            let mut resp = Html(render_reader_page(&page, saved_id.as_deref())).into_response();
            resp.headers_mut().insert(
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(READER_CSP),
            );
            resp
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Html(render_error_page("Read Failed", &err.to_string(), "/")),
        )
            .into_response(),
    }
}

pub async fn image_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<ImageQuery>,
) -> Response {
    let raw_url = query.url.unwrap_or_default();
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return (StatusCode::BAD_REQUEST, "missing image url").into_response();
    }
    if !state.allow_loopback_target {
        if let Err(err) = validate_target_url(trimmed) {
            return (StatusCode::FORBIDDEN, err.to_string()).into_response();
        }
    }

    let url_owned = trimmed.to_string();
    let max_width = query.max_width;
    let quality = query.quality;
    match state
        .execute_with_failover(|client| {
            let u = url_owned.clone();
            async move { client.fetch_image(&u, max_width, quality).await }
        })
        .await
    {
        Ok(img) => {
            state.stats.record(img.metrics);
            let wire = img.metrics.wire_bytes;
            let orig = img.original_bytes;
            let ctype = HeaderValue::from_str(&img.content_type)
                .unwrap_or_else(|_| HeaderValue::from_static("image/jpeg"));
            let mut resp = (StatusCode::OK, img.bytes).into_response();
            let hdrs = resp.headers_mut();
            hdrs.insert(CONTENT_TYPE, ctype);
            hdrs.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            if let Ok(v) = HeaderValue::from_str(&wire.to_string()) {
                hdrs.insert("x-mewser-wire-bytes", v);
            }
            if let Ok(v) = HeaderValue::from_str(&orig.to_string()) {
                hdrs.insert("x-mewser-original-bytes", v);
            }
            resp
        }
        Err(err) => err.into_response(),
    }
}

pub async fn asset_handler(Path(path): Path<String>) -> Response {
    if path.contains("..") || path.starts_with('/') {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let full_path = format!("assets/{path}");
    let Some(bytes) = get_asset_bytes(&full_path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = content_type_for(&path);
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    resp
}

fn content_type_for(path: &str) -> &'static str {
    if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with("manifest.json") {
        "application/manifest+json; charset=utf-8"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else {
        "text/plain; charset=utf-8"
    }
}

fn parse_omnibox_url(input: &str) -> Option<String> {
    if input.contains(char::is_whitespace) {
        return None;
    }
    if input.starts_with("http://") || input.starts_with("https://") {
        let parsed = Url::parse(input).ok()?;
        return Some(parsed.into());
    }
    if !input.contains('.') || input.starts_with('.') || input.ends_with('.') {
        return None;
    }
    let candidate = format!("https://{input}");
    let parsed = Url::parse(&candidate).ok()?;
    match parsed.host() {
        Some(Host::Domain(d)) if d.contains('.') => Some(parsed.into()),
        _ => None,
    }
}
