use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::header::{CONTENT_ENCODING, CONTENT_TYPE, SET_COOKIE};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mewser_core::{save_config, ConnectionBackend, CoreConfig, Profile};
use mewser_daemon::{start_daemon, DaemonConfig};
use mewser_proto::{
    encode_zstd_json, HealthResponse, SearchResponse, SearchResultItem, DEFAULT_ZSTD_LEVEL,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-daemon-pf-{label}-{}-{nanos}",
        std::process::id()
    ))
}

async fn spawn_gateway(label: &'static str, fail_search: bool) -> SocketAddr {
    let app = Router::new()
        .route(
            "/health",
            get(move || async move {
                Json(HealthResponse {
                    status: "ok".into(),
                    version: label.into(),
                })
            }),
        )
        .route(
            "/search",
            post(move || async move {
                if fail_search {
                    return (
                        StatusCode::BAD_GATEWAY,
                        [(CONTENT_TYPE, "text/plain"), (CONTENT_ENCODING, "identity")],
                        b"upstream down".to_vec(),
                    );
                }
                let resp = SearchResponse {
                    query: "rust".into(),
                    page: 1,
                    engine: label.into(),
                    results: vec![SearchResultItem {
                        title: format!("Result from {label}"),
                        url: "https://example.org/rust".into(),
                        snippet: "OK".into(),
                        domain: "example.org".into(),
                    }],
                };
                let body = encode_zstd_json(&resp, DEFAULT_ZSTD_LEVEL).expect("encode");
                (
                    StatusCode::OK,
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

async fn spawn_http_proxy(target: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
    let addr = listener.local_addr().expect("proxy addr");
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = match client.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                if let Ok(mut upstream) = tokio::net::TcpStream::connect(target).await {
                    let _ = upstream.write_all(&buf[..n]).await;
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
            });
        }
    });
    addr
}

async fn read_json(resp: reqwest::Response) -> Value {
    let text = resp.text().await.expect("body text");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("invalid json ({e}): {text}"))
}

async fn auth_session(client: &reqwest::Client, auth_url: &str) -> String {
    let resp = client.get(auth_url).send().await.expect("auth");
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    resp.headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

fn json_post(
    client: &reqwest::Client,
    url: String,
    cookie: &str,
    origin: &str,
    body: &Value,
) -> reqwest::RequestBuilder {
    client
        .post(url)
        .header("Cookie", cookie)
        .header("Origin", origin)
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(body).expect("json"))
}

#[tokio::test]
async fn direct_and_custom_proxy_connect_without_masterdns() {
    let dir = unique_temp_dir("backends");
    let config_path = dir.join("config.json");
    let gw_addr = spawn_gateway("direct-gw", false).await;
    let proxy_addr = spawn_http_proxy(gw_addr).await;

    let cfg = CoreConfig {
        active_profile_id: Some("direct-1".into()),
        profiles: vec![
            Profile {
                id: "direct-1".into(),
                name: "Direct".into(),
                backend: ConnectionBackend::Direct {
                    gateway_endpoint: format!("http://{gw_addr}"),
                },
                gateway_auth_token: None,
            },
            Profile {
                id: "proxy-1".into(),
                name: "Via Proxy".into(),
                backend: ConnectionBackend::CustomProxy {
                    proxy_url: format!("http://{proxy_addr}"),
                    gateway_endpoint: format!("http://{gw_addr}"),
                },
                gateway_auth_token: None,
            },
        ],
        auto_failover: false,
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
    let cookie = auth_session(&client, &daemon.auth_url()).await;

    // Direct connect works with no MasterDNS binary
    let resp = json_post(
        &client,
        format!("{base}/api/tunnel/connect"),
        &cookie,
        &base,
        &json!({}),
    )
    .send()
    .await
    .expect("connect direct");
    assert_eq!(resp.status(), StatusCode::OK);
    let status = read_json(resp).await;
    assert_eq!(status["active_backend"], "direct");
    assert!(status["tunnel_state"]["ConnectedExternal"]["label"]
        .as_str()
        .unwrap_or("")
        .contains("Direct"));

    // Switch to custom_proxy and connect without MasterDNS binary
    let resp = json_post(
        &client,
        format!("{base}/api/profiles/select"),
        &cookie,
        &base,
        &json!({ "id": "proxy-1" }),
    )
    .send()
    .await
    .expect("select proxy");
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = json_post(
        &client,
        format!("{base}/api/tunnel/connect"),
        &cookie,
        &base,
        &json!({}),
    )
    .send()
    .await
    .expect("connect proxy");
    assert_eq!(resp.status(), StatusCode::OK);
    let status = read_json(resp).await;
    assert_eq!(status["active_backend"], "custom_proxy");
    assert!(status["tunnel_state"]["ConnectedExternal"]["label"]
        .as_str()
        .unwrap_or("")
        .contains("Via Proxy"));

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn profile_crud_import_export_and_csrf_delete() {
    let dir = unique_temp_dir("crud");
    let config_path = dir.join("config.json");
    let daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path,
        masterdns_binary: None,
        allow_loopback_target: false,
    })
    .await
    .expect("start daemon");
    let base = format!("http://{}", daemon.bound_addr());
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client");
    let cookie = auth_session(&client, &daemon.auth_url()).await;

    // Create profile
    let resp = json_post(
        &client,
        format!("{base}/api/profiles"),
        &cookie,
        &base,
        &json!({
            "id": "p-a",
            "name": "Alpha",
            "backend": { "type": "direct", "gateway_endpoint": "https://alpha.example.org" },
            "gateway_auth_token": "tok-alpha"
        }),
    )
    .send()
    .await
    .expect("upsert");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(body["active_profile_id"], "p-a");
    assert_eq!(body["profiles"].as_array().unwrap().len(), 1);

    // Export active profile as mewser://v1/...
    let resp = client
        .get(format!("{base}/api/profile/export-uri"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("export");
    assert_eq!(resp.status(), StatusCode::OK);
    let exp = read_json(resp).await;
    let uri = exp["uri"].as_str().expect("uri");
    assert!(uri.starts_with("mewser://v1/"));

    // Import the exported URI as a new profile and activate it
    let resp = json_post(
        &client,
        format!("{base}/api/profile/import-uri"),
        &cookie,
        &base,
        &json!({ "uri": uri }),
    )
    .send()
    .await
    .expect("import");
    assert_eq!(resp.status(), StatusCode::OK);
    let imp = read_json(resp).await;
    let imported_id = imp["profile"]["id"].as_str().expect("id").to_string();
    assert_eq!(imp["active_profile_id"], imported_id);
    assert_eq!(imp["profiles"].as_array().unwrap().len(), 2);

    // Cross-origin DELETE -> 403
    let resp = client
        .delete(format!("{base}/api/profiles/{imported_id}"))
        .header("Cookie", &cookie)
        .header("Origin", "http://evil.com")
        .send()
        .await
        .expect("csrf delete");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Same-origin DELETE succeeds and falls back active_profile_id to p-a
    let resp = client
        .delete(format!("{base}/api/profiles/{imported_id}"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .send()
        .await
        .expect("delete");
    assert_eq!(resp.status(), StatusCode::OK);
    let after = read_json(resp).await;
    assert_eq!(after["active_profile_id"], "p-a");
    assert_eq!(after["profiles"].as_array().unwrap().len(), 1);

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn auto_failover_switches_to_healthy_fallback_profile() {
    let dir = unique_temp_dir("failover");
    let config_path = dir.join("config.json");
    let bad_gw = spawn_gateway("primary-bad", true).await;
    let good_gw = spawn_gateway("backup-ok", false).await;

    let cfg = CoreConfig {
        active_profile_id: Some("bad".into()),
        profiles: vec![
            Profile {
                id: "bad".into(),
                name: "Primary".into(),
                backend: ConnectionBackend::Direct {
                    gateway_endpoint: format!("http://{bad_gw}"),
                },
                gateway_auth_token: None,
            },
            Profile {
                id: "good".into(),
                name: "Backup".into(),
                backend: ConnectionBackend::Direct {
                    gateway_endpoint: format!("http://{good_gw}"),
                },
                gateway_auth_token: None,
            },
        ],
        auto_failover: true,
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
    let cookie = auth_session(&client, &daemon.auth_url()).await;

    let resp = client
        .get(format!("{base}/search?q=rust"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("search failover");
    assert_eq!(resp.status(), StatusCode::OK);
    let html = resp.text().await.expect("html");
    assert!(html.contains("Result from backup-ok"), "html: {html}");

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
