use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::header::{CONTENT_ENCODING, CONTENT_TYPE, SET_COOKIE};
use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use mewser_core::{save_config, ConnectionBackend, CoreConfig, Profile};
use mewser_daemon::{start_daemon, DaemonConfig};
use mewser_proto::{
    encode_zstd_json, ContentBlock, ExtractedPage, HeadingItem, DEFAULT_ZSTD_LEVEL,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-daemon-p3-{label}-{}-{nanos}",
        std::process::id()
    ))
}

async fn spawn_zstd_gateway() -> SocketAddr {
    let page = ExtractedPage {
        url: "https://example.org/bilingual".into(),
        title: "راهنمای فارسی / English Guide".into(),
        description: Some("Bilingual offline reader test".into()),
        headings: vec![
            HeadingItem {
                level: 2,
                text: "مقدمه".into(),
            },
            HeadingItem {
                level: 2,
                text: "Compression Details".into(),
            },
        ],
        content: vec![
            ContentBlock::Heading {
                level: 2,
                text: "مقدمه".into(),
            },
            ContentBlock::Paragraph {
                text: "این یک متن آزمایشی برای بررسی خواندن آفلاین و فشرده‌سازی زداستدی است.".into(),
            },
            ContentBlock::Heading {
                level: 2,
                text: "Compression Details".into(),
            },
            ContentBlock::Paragraph {
                text: "Repeated prose ensures zstd compresses the extracted payload effectively over low-bandwidth DNS tunnels. ".repeat(12),
            },
        ],
        links: vec![],
    };
    let compressed = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("encode");

    let app = Router::new().route(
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
async fn stats_bookmarks_offline_reader_and_pwa_manifest() {
    let dir = unique_temp_dir("all");
    let config_path = dir.join("config.json");
    let gw_addr = spawn_zstd_gateway().await;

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
        auto_failover: false,
        timeout_secs: 5,
        ..CoreConfig::default()
    };
    save_config(&config_path, &cfg).expect("save config");

    let daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path: config_path.clone(),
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

    // PWA manifest is served with manifest MIME type
    let manifest_resp = client
        .get(format!("{base}/assets/manifest.json"))
        .send()
        .await
        .expect("manifest");
    assert_eq!(manifest_resp.status(), StatusCode::OK);
    let mtype = manifest_resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(mtype.contains("manifest+json"), "content-type: {mtype}");
    let manifest = read_json(manifest_resp).await;
    assert_eq!(manifest["name"], "Mewser");
    assert_eq!(manifest["display"], "standalone");

    // Initial stats are zero
    let initial_stats = read_json(
        client
            .get(format!("{base}/api/stats"))
            .header("Cookie", &cookie)
            .send()
            .await
            .expect("stats"),
    )
    .await;
    assert_eq!(initial_stats["requests_count"], 0);

    // Subscribe to SSE before reading article
    let mut sse = client
        .get(format!("{base}/api/events"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("sse");

    // Read article -> renders bilingual dir="auto", TOC, reading time, and Save button
    let target_url = "https://example.org/bilingual";
    let read_resp = client
        .get(format!("{base}/read?url={target_url}"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("read");
    assert_eq!(read_resp.status(), StatusCode::OK);
    let html = read_resp.text().await.expect("html");
    assert!(html.contains(r#"<details class="toc">"#));
    assert!(html.contains(r#"dir="auto""#));
    assert!(html.contains("min read"));
    assert!(html.contains("Save Offline"));

    // Stats updated with zstd savings
    let stats = read_json(
        client
            .get(format!("{base}/api/stats"))
            .header("Cookie", &cookie)
            .send()
            .await
            .expect("stats after"),
    )
    .await;
    assert_eq!(stats["requests_count"], 1);
    let wire = stats["total_wire_bytes"].as_u64().unwrap();
    let raw = stats["total_raw_bytes"].as_u64().unwrap();
    assert!(wire > 0 && raw > wire, "wire={wire}, raw={raw}");

    // SSE received stats event
    let mut seen_sse = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !seen_sse.contains("event: stats") {
        match tokio::time::timeout(Duration::from_millis(300), sse.chunk()).await {
            Ok(Ok(Some(chunk))) => seen_sse.push_str(&String::from_utf8_lossy(&chunk)),
            _ => break,
        }
    }
    assert!(seen_sse.contains("event: stats"), "sse: {seen_sse}");
    drop(sse);

    // Cross-origin POST /api/bookmarks -> 403
    let resp = client
        .post(format!("{base}/api/bookmarks"))
        .header("Cookie", &cookie)
        .header("Origin", "http://evil.com")
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(&json!({ "url": target_url })).unwrap())
        .send()
        .await
        .expect("csrf");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Save cached article offline
    let resp = client
        .post(format!("{base}/api/bookmarks"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(&json!({ "url": target_url })).unwrap())
        .send()
        .await
        .expect("save bookmark");
    assert_eq!(resp.status(), StatusCode::OK);
    let meta = read_json(resp).await;
    let bm_id = meta["id"].as_str().expect("id").to_string();
    assert_eq!(meta["host"], "example.org");

    // List bookmarks contains the saved entry
    let list = read_json(
        client
            .get(format!("{base}/api/bookmarks"))
            .header("Cookie", &cookie)
            .send()
            .await
            .expect("list"),
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], bm_id);

    // Shut down daemon and restart with NO valid gateway (offline) — bookmark still renders!
    daemon.shutdown().await;
    let offline_cfg = CoreConfig {
        active_profile_id: Some("dead".into()),
        profiles: vec![Profile {
            id: "dead".into(),
            name: "Dead".into(),
            backend: ConnectionBackend::Direct {
                gateway_endpoint: "http://127.0.0.1:1".into(),
            },
            gateway_auth_token: None,
        }],
        auto_failover: false,
        timeout_secs: 1,
        ..CoreConfig::default()
    };
    save_config(&config_path, &offline_cfg).expect("save offline config");

    let offline_daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path,
        masterdns_binary: None,
        allow_loopback_target: true,
    })
    .await
    .expect("start offline daemon");
    let offline_base = format!("http://{}", offline_daemon.bound_addr());
    let offline_cookie = client
        .get(offline_daemon.auth_url())
        .send()
        .await
        .expect("offline auth")
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let bm_html_resp = client
        .get(format!("{offline_base}/bookmarks/{bm_id}"))
        .header("Cookie", &offline_cookie)
        .send()
        .await
        .expect("offline read");
    assert_eq!(bm_html_resp.status(), StatusCode::OK);
    let bm_html = bm_html_resp.text().await.expect("bm html");
    assert!(bm_html.contains("راهنمای فارسی"));
    assert!(bm_html.contains("Compression Details"));
    assert!(bm_html.contains("Saved Offline"));

    // Delete bookmark
    let del_resp = client
        .delete(format!("{offline_base}/api/bookmarks/{bm_id}"))
        .header("Cookie", &offline_cookie)
        .header("Origin", &offline_base)
        .send()
        .await
        .expect("delete");
    assert_eq!(del_resp.status(), StatusCode::OK);

    let gone_resp = client
        .get(format!("{offline_base}/bookmarks/{bm_id}"))
        .header("Cookie", &offline_cookie)
        .send()
        .await
        .expect("gone");
    assert_eq!(gone_resp.status(), StatusCode::NOT_FOUND);

    offline_daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
