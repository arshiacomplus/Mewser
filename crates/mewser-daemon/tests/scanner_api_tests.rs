use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::header::{CONTENT_TYPE, SET_COOKIE};
use axum::http::StatusCode;
use mewser_core::dns_wire::{RCODE_NOERROR, RCODE_NXDOMAIN, RCODE_REFUSED, TYPE_A};
use mewser_daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
use tokio::net::UdpSocket;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-daemon-scan-{label}-{}-{nanos}",
        std::process::id()
    ))
}

fn mock_reply(query: &[u8], rcode: u8, answer: Option<(u16, Vec<u8>)>) -> Vec<u8> {
    let mut resp = Vec::new();
    resp.extend_from_slice(&query[0..2]);
    resp.extend_from_slice(&(0x8180u16 | rcode as u16).to_be_bytes());
    resp.extend_from_slice(&1u16.to_be_bytes());
    resp.extend_from_slice(&u16::from(answer.is_some()).to_be_bytes());
    resp.extend_from_slice(&0u32.to_be_bytes());
    let mut pos = 12;
    while pos < query.len() && query[pos] != 0 {
        pos += 1 + query[pos] as usize;
    }
    resp.extend_from_slice(&query[12..(pos + 5).min(query.len())]);
    if let Some((rtype, rdata)) = answer {
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&rtype.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&60u32.to_be_bytes());
        resp.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        resp.extend_from_slice(&rdata);
    }
    resp
}

async fn spawn_dns(mode: &'static str) -> SocketAddr {
    let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
    let addr = sock.local_addr().expect("addr");
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
            let reply = match mode {
                "healthy" => Some(mock_reply(&buf[..n], RCODE_NXDOMAIN, None)),
                "hijack" => Some(mock_reply(
                    &buf[..n],
                    RCODE_NOERROR,
                    Some((TYPE_A, vec![10, 0, 0, 9])),
                )),
                "refused" => Some(mock_reply(&buf[..n], RCODE_REFUSED, None)),
                _ => None,
            };
            if let Some(pkt) = reply {
                let _ = sock.send_to(&pkt, peer).await;
            }
        }
    });
    addr
}

async fn read_json(resp: reqwest::Response) -> Value {
    let text = resp.text().await.expect("text");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("bad json ({e}): {text}"))
}

#[tokio::test]
async fn scan_status_sse_and_cancel_endpoints() {
    let dir = unique_temp_dir("api");
    let daemon = start_daemon(DaemonConfig {
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        config_path: dir.join("config.json"),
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

    let resp = client.get(daemon.auth_url()).send().await.expect("auth");
    let cookie = resp
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Unauthenticated & CSRF blocked
    let resp = client
        .post(format!("{base}/api/resolvers/scan"))
        .send()
        .await
        .expect("unauth");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let resp = client
        .post(format!("{base}/api/resolvers/scan"))
        .header("Cookie", &cookie)
        .header("Origin", "http://evil.com")
        .header(CONTENT_TYPE, "application/json")
        .body(b"{}".to_vec())
        .send()
        .await
        .expect("csrf");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Invalid empty resolver list -> 400
    let resp = client
        .post(format!("{base}/api/resolvers/scan"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(&json!({ "resolvers_raw": "# only comment" })).unwrap())
        .send()
        .await
        .expect("empty");
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Start SSE listener before starting scan
    let mut sse = client
        .get(format!("{base}/api/events"))
        .header("Cookie", &cookie)
        .send()
        .await
        .expect("sse");

    let healthy = spawn_dns("healthy").await;
    let hijack = spawn_dns("hijack").await;
    let refused = spawn_dns("refused").await;
    let silent = spawn_dns("silent").await;

    let resolvers_raw = format!("{refused}\n{hijack}\n{healthy}\n");
    let resp = client
        .post(format!("{base}/api/resolvers/scan"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .header(CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&json!({
                "resolvers_raw": resolvers_raw,
                "timeout_ms": 200,
                "concurrency": 4
            }))
            .unwrap(),
        )
        .send()
        .await
        .expect("start scan");
    assert_eq!(resp.status(), StatusCode::OK);
    let started = read_json(resp).await;
    assert_eq!(started["total"], 3);
    assert_eq!(started["truncated"], 0);

    // Poll /api/resolvers/scan/status until complete
    let mut final_snap = Value::Null;
    for _ in 0..40 {
        let resp = client
            .get(format!("{base}/api/resolvers/scan/status"))
            .header("Cookie", &cookie)
            .send()
            .await
            .expect("status");
        assert_eq!(resp.status(), StatusCode::OK);
        let snap = read_json(resp).await;
        if snap["running"] == false && snap["tested"] == 3 {
            final_snap = snap;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(final_snap["healthy"], 1, "snap: {final_snap}");
    assert_eq!(final_snap["results"][0]["endpoint"], healthy.to_string());
    assert_eq!(final_snap["results"][0]["status"], "healthy");
    assert_eq!(final_snap["results"][1]["status"], "hijacked");
    assert_eq!(final_snap["results"][2]["status"], "refused");

    // Verify SSE stream carried scan_progress / scan_done events
    let mut seen_sse = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !seen_sse.contains("scan_done") {
        match tokio::time::timeout(Duration::from_millis(300), sse.chunk()).await {
            Ok(Ok(Some(chunk))) => seen_sse.push_str(&String::from_utf8_lossy(&chunk)),
            _ => break,
        }
    }
    assert!(seen_sse.contains("scan_done"), "sse: {seen_sse}");
    drop(sse);

    // Start a slow scan and cancel it
    let resp = client
        .post(format!("{base}/api/resolvers/scan"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .header(CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&json!({
                "resolvers_raw": silent.to_string(),
                "timeout_ms": 5000,
                "concurrency": 1
            }))
            .unwrap(),
        )
        .send()
        .await
        .expect("start slow");
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = client
        .post(format!("{base}/api/resolvers/scan/cancel"))
        .header("Cookie", &cookie)
        .header("Origin", &base)
        .send()
        .await
        .expect("cancel");
    assert_eq!(resp.status(), StatusCode::OK);
    let cancelled = read_json(resp).await;
    assert_eq!(cancelled["running"], false);
    assert_eq!(cancelled["cancelled"], true);

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
