use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::header::{
    CACHE_CONTROL, CONTENT_ENCODING, CONTENT_SECURITY_POLICY, CONTENT_TYPE, SET_COOKIE,
};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use mewser_core::{save_config, ConnectionBackend, CoreConfig, Profile};
use mewser_daemon::{start_daemon, DaemonConfig};
use mewser_proto::{encode_zstd_json, ContentBlock, ExtractedPage, DEFAULT_ZSTD_LEVEL};
use serde_json::Value;
use tokio::net::TcpListener;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-daemon-img-{label}-{}-{nanos}",
        std::process::id()
    ))
}

async fn spawn_mock_gateway() -> SocketAddr {
    let page = ExtractedPage {
        url: "https://example.org/with-image".into(),
        title: "Photo Story".into(),
        description: None,
        headings: vec![],
        content: vec![
            ContentBlock::Paragraph {
                text: "Look at this diagram.".into(),
            },
            ContentBlock::ImagePlaceholder {
                alt: Some("Architecture diagram".into()),
                src: "https://example.org/arch.png".into(),
            },
        ],
        links: vec![],
    };
    let compressed = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("encode");
    let fake_jpeg = vec![
        0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0xFF, 0xD9,
    ];

    let app = Router::new()
        .route(
            "/extract",
            post(move || {
                let body = compressed.clone();
                async move {
                    (
                        [
                            (CONTENT_TYPE, "application/json"),
                            (CONTENT_ENCODING, "zstd"),
                        ],
                        body,
                    )
                }
            }),
        )
        .route(
            "/image",
            get(move || {
                let body = fake_jpeg.clone();
                async move {
                    (
                        [
                            (CONTENT_TYPE, "image/jpeg"),
                            ("x-original-bytes".parse().unwrap(), "2048"),
                            ("x-compressed-bytes".parse().unwrap(), "12"),
                        ],
                        body,
                    )
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

async fn read_json(resp: reqwest::Response) -> Value {
    let text = resp.text().await.expect("text");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("bad json ({e}): {text}"))
}

#[tokio::test]
async fn daemon_image_proxy_auth_csp_and_stats() {
    let dir = unique_temp_dir("proxy");
    let config_path = dir.join("config.json");
    let gw_addr = spawn_mock_gateway().await;

    let cfg = CoreConfig {
        active_profile_id: Some("p1".into()),
        profiles: vec![Profile {
            id: "p1".into(),
            name: "Direct".into(),
            backend: ConnectionBackend::Direct {
                gateway_endpoint: format!("http://{gw_addr}"),
            },
            gateway_auth_token: None,
        }],
        timeout_secs: 5,
        ..CoreConfig::default()
    };
    save_config(&config_path, &cfg).expect("save config");

    let daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path,
        masterdns_binary: None,
        allow_loopback_target: true,
    })
    .await
    .expect("start daemon");

    let base = format!("http://{}", daemon.bound_addr());
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client");

    // Unauthenticated /api/image -> 401
    let resp = client
        .get(format!("{base}/api/image?url=https://example.org/arch.png"))
        .send()
        .await
        .expect("unauth");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let cookie = client
        .get(daemon.auth_url())
        .send()
        .await
        .expect("auth")
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Reader page emits strict CSP blocking external images and zero external <img src>
    let read_resp = client
        .get(format!("{base}/read?url=https://example.org/with-image"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("read");
    assert_eq!(read_resp.status(), StatusCode::OK);
    let csp = read_resp
        .headers()
        .get(CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("img-src 'self' blob: data:"), "csp: {csp}");
    let html = read_resp.text().await.expect("html");
    assert!(!html.contains(r#"<img src="https://"#));
    assert!(html.contains("Load Image"));
    assert!(html.contains("Load All Images"));
    assert!(html.contains("Architecture diagram"));

    // Proxy /api/image returns image/jpeg + cache/byte headers and updates StatsState
    let img_resp = client
        .get(format!("{base}/api/image?url=https://example.org/arch.png"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("image");
    assert_eq!(img_resp.status(), StatusCode::OK);
    assert_eq!(
        img_resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/jpeg")
    );
    assert_eq!(
        img_resp
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, max-age=3600")
    );
    assert_eq!(
        img_resp
            .headers()
            .get("x-mewser-wire-bytes")
            .and_then(|v| v.to_str().ok()),
        Some("12")
    );
    assert_eq!(
        img_resp
            .headers()
            .get("x-mewser-original-bytes")
            .and_then(|v| v.to_str().ok()),
        Some("2048")
    );

    let stats = read_json(
        client
            .get(format!("{base}/api/stats"))
            .header("Cookie", &cookie)
            .send()
            .await
            .expect("stats"),
    )
    .await;
    assert_eq!(stats["requests_count"], 2);
    assert!(stats["total_raw_bytes"].as_u64().unwrap() >= 2048);

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
