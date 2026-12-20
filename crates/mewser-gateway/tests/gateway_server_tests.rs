use std::net::SocketAddr;

use axum::http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, LOCATION};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use mewser_gateway::{build_router, GatewayConfig, SearchBackend};
use mewser_proto::{
    decode_zstd_json, ApiError, ErrorCode, ExtractRequest, ExtractedPage, HealthResponse,
    SearchRequest, SearchResponse, DEFAULT_MAX_DECOMPRESSED_BYTES,
};
use serde_json::json;
use tokio::net::TcpListener;

const TOKEN: &str = "gateway-test-token";

async fn spawn_router(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

async fn spawn_mock_origin() -> SocketAddr {
    let app = Router::new()
        .route(
            "/article",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/html")],
                    "<html><head><title>Origin Title</title></head><body><main><h1>Hello</h1><p>World</p><a href=\"/next\">Next</a></main></body></html>",
                )
            }),
        )
        .route(
            "/redirect",
            get(|| async { (StatusCode::FOUND, [(LOCATION, "http://127.0.0.1/")]) }),
        );
    spawn_router(app).await
}

async fn spawn_mock_searxng() -> SocketAddr {
    let app = Router::new().route(
        "/search",
        get(|| async {
            Json(json!({
                "results": [
                    {
                        "title": "<b>Mewser</b> Docs",
                        "url": "https://example.org/docs/mewser",
                        "content": "Fast <em>text-first</em>   reader."
                    }
                ]
            }))
        }),
    );
    spawn_router(app).await
}

fn zstd_decode_response<T: serde::de::DeserializeOwned>(
    headers: &reqwest::header::HeaderMap,
    bytes: &[u8],
) -> T {
    assert_eq!(
        headers.get(CONTENT_ENCODING).and_then(|v| v.to_str().ok()),
        Some("zstd")
    );
    decode_zstd_json(bytes, DEFAULT_MAX_DECOMPRESSED_BYTES).expect("decode zstd")
}

#[tokio::test]
async fn health_auth_extract_redirect_and_search_flows() {
    let origin_addr = spawn_mock_origin().await;
    let searxng_addr = spawn_mock_searxng().await;

    let gw_addr = spawn_router(build_router(GatewayConfig {
        auth_token: Some(TOKEN.into()),
        search_backend: SearchBackend::Searxng {
            base_url: format!("http://{searxng_addr}"),
        },
        allow_loopback_for_testing: true,
        ..GatewayConfig::default()
    }))
    .await;

    let strict_gw_addr = spawn_router(build_router(GatewayConfig {
        auth_token: Some(TOKEN.into()),
        allow_loopback_for_testing: false,
        ..GatewayConfig::default()
    }))
    .await;

    let client = reqwest::Client::new();

    // 1. GET /health (no auth)
    let resp = client
        .get(format!("http://{gw_addr}/health"))
        .send()
        .await
        .expect("health req");
    assert_eq!(resp.status(), StatusCode::OK);
    let health: HealthResponse = resp
        .text()
        .await
        .map(|s| serde_json::from_str(&s).expect("json"))
        .expect("text");
    assert_eq!(health.status, "ok");
    assert_eq!(health.version, env!("CARGO_PKG_VERSION"));

    // 2. Missing and invalid Bearer tokens -> 401 Unauthorized
    for auth in [None, Some("Bearer wrong-token")] {
        let mut req = client
            .post(format!("http://{gw_addr}/extract"))
            .header(ACCEPT_ENCODING, "zstd")
            .body(
                serde_json::to_vec(&ExtractRequest {
                    url: format!("http://{origin_addr}/article"),
                    max_chars: None,
                })
                .expect("json"),
            )
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if let Some(val) = auth {
            req = req.header(reqwest::header::AUTHORIZATION, val);
        }
        let resp = req.send().await.expect("unauth req");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let headers = resp.headers().clone();
        let bytes = resp.bytes().await.expect("bytes");
        let err: ApiError = zstd_decode_response(&headers, &bytes);
        assert_eq!(err.code, ErrorCode::Unauthorized);
    }

    // 3. POST /extract with zstd compression
    let resp = client
        .post(format!("http://{gw_addr}/extract"))
        .header(ACCEPT_ENCODING, "zstd")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&ExtractRequest {
                url: format!("http://{origin_addr}/article"),
                max_chars: None,
            })
            .expect("json"),
        )
        .send()
        .await
        .expect("extract req");
    assert_eq!(resp.status(), StatusCode::OK);
    let headers = resp.headers().clone();
    let bytes = resp.bytes().await.expect("bytes");
    let page: ExtractedPage = zstd_decode_response(&headers, &bytes);
    assert_eq!(page.title, "Origin Title");
    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].href, format!("http://{origin_addr}/next"));

    // 4. Direct SSRF block when allow_loopback_for_testing is false
    let resp = client
        .post(format!("http://{strict_gw_addr}/extract"))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&ExtractRequest {
                url: "http://127.0.0.1:8080/admin".into(),
                max_chars: None,
            })
            .expect("json"),
        )
        .send()
        .await
        .expect("ssrf req");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let err: ApiError = serde_json::from_slice(&resp.bytes().await.expect("bytes")).expect("json");
    assert_eq!(err.code, ErrorCode::SsrfBlocked);

    // 5. Redirect hop to 127.0.0.1 is blocked by SSRF check
    let resp = client
        .post(format!("http://{gw_addr}/extract"))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&ExtractRequest {
                url: format!("http://{origin_addr}/redirect"),
                max_chars: None,
            })
            .expect("json"),
        )
        .send()
        .await
        .expect("redirect req");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let err: ApiError = serde_json::from_slice(&resp.bytes().await.expect("bytes")).expect("json");
    assert_eq!(err.code, ErrorCode::SsrfBlocked);

    // 6. POST /search with SearXNG + zstd
    let resp = client
        .post(format!("http://{gw_addr}/search"))
        .header(ACCEPT_ENCODING, "zstd")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&SearchRequest {
                query: "mewser".into(),
                page: 1,
                limit: 5,
            })
            .expect("json"),
        )
        .send()
        .await
        .expect("search req");
    assert_eq!(resp.status(), StatusCode::OK);
    let headers = resp.headers().clone();
    let bytes = resp.bytes().await.expect("bytes");
    let search: SearchResponse = zstd_decode_response(&headers, &bytes);
    assert_eq!(search.engine, "searxng");
    assert_eq!(search.results.len(), 1);
    assert_eq!(search.results[0].title, "Mewser Docs");
    assert_eq!(search.results[0].domain, "example.org");
    assert_eq!(search.results[0].snippet, "Fast text-first reader.");
}
