use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::header::{CONTENT_ENCODING, CONTENT_TYPE, SET_COOKIE};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mewser_core::{
    load_config, save_config, ConnectionBackend, CoreConfig, Profile, TunnelTransport,
};
use mewser_daemon::{start_daemon, DaemonConfig, DaemonError};
use mewser_proto::{
    encode_zstd_json, ContentBlock, ExtractedPage, HeadingItem, HealthResponse, LinkItem,
    SearchResponse, SearchResultItem, DEFAULT_ZSTD_LEVEL,
};
use serde_json::json;
use tokio::net::TcpListener;

const GW_TOKEN: &str = "gw-secret-token";
const ENC_KEY: &str = "enc-super-secret";

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-daemon-{label}-{}-{nanos}",
        std::process::id()
    ))
}

async fn spawn_mock_gateway() -> SocketAddr {
    let app = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(HealthResponse {
                    status: "ok".into(),
                    version: "0.2.0".into(),
                })
            }),
        )
        .route(
            "/search",
            post(|| async {
                let resp = SearchResponse {
                    query: "rust".into(),
                    page: 1,
                    engine: "mock".into(),
                    results: vec![SearchResultItem {
                        title: "Rust <script>alert(1)</script>".into(),
                        url: "https://example.org/rust".into(),
                        snippet: "Safe systems <b>lang</b> <script>x</script>".into(),
                        domain: "example.org".into(),
                    }],
                };
                let body = encode_zstd_json(&resp, DEFAULT_ZSTD_LEVEL).expect("encode");
                (
                    [
                        (CONTENT_TYPE, "application/json"),
                        (CONTENT_ENCODING, "zstd"),
                    ],
                    body,
                )
            }),
        )
        .route(
            "/extract",
            post(|| async {
                let page = ExtractedPage {
                    url: "https://example.org/rust".into(),
                    title: "Title <script>alert(1)</script>".into(),
                    description: Some("Desc <img src=x onerror=alert(1)>".into()),
                    headings: vec![HeadingItem {
                        level: 2,
                        text: "Intro".into(),
                    }],
                    content: vec![
                        ContentBlock::Heading {
                            level: 2,
                            text: "Intro".into(),
                        },
                        ContentBlock::Paragraph {
                            text: "Body <script>alert(1)</script>".into(),
                        },
                    ],
                    links: vec![LinkItem {
                        text: "Next page".into(),
                        href: "https://example.org/next".into(),
                    }],
                };
                let body = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("encode");
                (
                    [
                        (CONTENT_TYPE, "application/json"),
                        (CONTENT_ENCODING, "zstd"),
                    ],
                    body,
                )
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

fn seed_config(path: &std::path::Path, gw_addr: SocketAddr) {
    let cfg = CoreConfig {
        active_profile_id: Some("p1".into()),
        profiles: vec![Profile {
            id: "p1".into(),
            name: "Local".into(),
            backend: ConnectionBackend::MasterDns {
                domain: "t.example.org".into(),
                resolvers: vec!["1.1.1.1:53".into()],
                encryption_method: 1,
                encryption_key: ENC_KEY.into(),
                transport: TunnelTransport::FixedTcp { endpoint: gw_addr },
                extra_args: vec![],
            },
            gateway_auth_token: Some(GW_TOKEN.into()),
        }],
        auto_failover: false,
        gateway_auth_token: Some(GW_TOKEN.into()),
        timeout_secs: 5,
        ..CoreConfig::default()
    };
    save_config(path, &cfg).expect("save seed config");
}

#[tokio::test]
async fn rejects_non_loopback_bind_addr() {
    let dir = unique_temp_dir("non-loopback");
    let cfg = DaemonConfig {
        bind_addr: "0.0.0.0:0".parse().expect("addr"),
        config_path: dir.join("config.json"),
        masterdns_binary: None,
        allow_loopback_target: false,
    };
    let err = match start_daemon(cfg).await {
        Ok(_) => panic!("expected non-loopback bind rejection"),
        Err(err) => err,
    };
    assert!(matches!(err, DaemonError::NonLoopbackBind(_)));
}

#[tokio::test]
async fn enforces_security_renders_ui_streams_sse_and_persists_config() {
    let dir = unique_temp_dir("e2e");
    let config_path = dir.join("config.json");
    let gw_addr = spawn_mock_gateway().await;
    seed_config(&config_path, gw_addr);

    let daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path: config_path.clone(),
        masterdns_binary: None,
        allow_loopback_target: false,
    })
    .await
    .expect("start daemon");

    let base = format!("http://{}", daemon.bound_addr());
    let auth_url = daemon.auth_url();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client");

    // Spoofed Host header -> 403
    let resp = client
        .get(format!("{base}/api/status"))
        .header("Host", "evil.com")
        .send()
        .await
        .expect("spoofed host");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Unauthenticated / and /api/status -> 401
    let resp = client.get(format!("{base}/")).send().await.expect("home");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = client
        .get(format!("{base}/api/status"))
        .send()
        .await
        .expect("status");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Bootstrap auth URL -> 303 with HttpOnly; SameSite=Lax cookie
    let resp = client.get(&auth_url).send().await.expect("auth");
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let set_cookie = resp
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("set-cookie");
    assert!(set_cookie.contains("HttpOnly"), "cookie: {set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "cookie: {set_cookie}");
    let session_cookie = set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string();

    // Reusing bootstrap token without session cookie -> 401
    let resp = client.get(&auth_url).send().await.expect("auth reuse");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Cross-origin POST /api/config -> 403
    let resp = client
        .post(format!("{base}/api/config"))
        .header("Cookie", &session_cookie)
        .header("Origin", "http://evil.com")
        .json_body(&json!({}))
        .send()
        .await
        .expect("csrf");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Search renders escaped results with /read?url=... links
    let resp = client
        .get(format!("{base}/search?q=rust"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("search");
    assert_eq!(resp.status(), StatusCode::OK);
    let html = resp.text().await.expect("html");
    assert!(html.contains("/read?url=https%3A%2F%2Fexample.org%2Frust"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));

    // Reader escapes title/body and rewrites links
    let resp = client
        .get(format!("{base}/read?url=https%3A%2F%2Fexample.org%2Frust"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("read");
    assert_eq!(resp.status(), StatusCode::OK);
    let html = resp.text().await.expect("reader html");
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains("/read?url=https%3A%2F%2Fexample.org%2Fnext"));

    // SSE /api/events streams text/event-stream with initial state event
    let mut sse_resp = client
        .get(format!("{base}/api/events"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("sse");
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let ctype = sse_resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ctype.starts_with("text/event-stream"), "ctype: {ctype}");
    let chunk = tokio::time::timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .expect("sse timeout")
        .expect("sse read")
        .expect("sse chunk");
    let sse_text = String::from_utf8_lossy(&chunk);
    assert!(sse_text.contains("event: state"), "sse: {sse_text}");
    assert!(sse_text.contains("Disconnected"), "sse: {sse_text}");
    drop(sse_resp);

    // GET /assets/favicon.svg returns 200 image/svg+xml
    let resp = client
        .get(format!("{base}/assets/favicon.svg"))
        .send()
        .await
        .expect("favicon");
    assert_eq!(resp.status(), StatusCode::OK);
    let fav_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(fav_type, "image/svg+xml");

    // GET /api/config returns plain stored values; POST /api/config persists updates
    let resp = client
        .get(format!("{base}/api/config"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("get config");
    assert_eq!(resp.status(), StatusCode::OK);
    let text = resp.text().await.expect("cfg text");
    assert!(text.contains(GW_TOKEN));
    assert!(text.contains(ENC_KEY));
    assert!(!text.contains("********"));

    let mut payload: serde_json::Value = serde_json::from_str(&text).expect("json");
    payload["timeout_secs"] = json!(22);
    payload["gateway_auth_token"] = json!("updated-gw-token");
    payload["profiles"][0]["backend"]["encryption_key"] = json!("updated-enc-key");
    let resp = client
        .post(format!("{base}/api/config"))
        .header("Cookie", &session_cookie)
        .header("Origin", &base)
        .json_body(&payload)
        .send()
        .await
        .expect("post config");
    assert_eq!(resp.status(), StatusCode::OK);
    let post_text = resp.text().await.expect("post cfg text");
    assert!(post_text.contains("updated-gw-token"));
    assert!(post_text.contains("updated-enc-key"));

    let saved = load_config(&config_path).expect("reload config");
    assert_eq!(saved.timeout_secs, 22);
    assert_eq!(
        saved.gateway_auth_token.as_deref(),
        Some("updated-gw-token")
    );
    match &saved.profiles[0].backend {
        ConnectionBackend::MasterDns { encryption_key, .. } => {
            assert_eq!(encryption_key, "updated-enc-key");
        }
        other => panic!("expected MasterDns backend, got {other:?}"),
    }

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

trait JsonBodyExt {
    fn json_body(self, value: &serde_json::Value) -> Self;
}

impl JsonBodyExt for reqwest::RequestBuilder {
    fn json_body(self, value: &serde_json::Value) -> Self {
        self.header(CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(value).expect("serialize body"))
    }
}
