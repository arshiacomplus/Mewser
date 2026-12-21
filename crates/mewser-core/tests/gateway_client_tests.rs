use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mewser_core::{CoreError, GatewayClient, GatewayClientConfig, Socks5Auth, TunnelTransport};
use mewser_proto::{
    encode_zstd_json, ApiError, ContentBlock, ErrorCode, ExtractRequest, ExtractedPage,
    HealthResponse, ProtoError, SearchRequest, SearchResponse, SearchResultItem,
    DEFAULT_ZSTD_LEVEL,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TEST_TOKEN: &str = "gw-secret-token";

async fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let headers_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = headers_str.lines();
    let req_line = lines.next()?.split_whitespace().collect::<Vec<_>>();
    if req_line.len() < 2 {
        return None;
    }
    let method = req_line[0].to_string();
    let path = req_line[1].to_string();

    let mut content_length = 0usize;
    let mut auth = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().to_string();
            }
        }
    }

    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = buf[header_end..header_end + content_length].to_vec();
    Some((method, path, auth, body))
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_encoding: Option<&str>,
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(enc) = content_encoding {
        head.push_str(&format!("Content-Encoding: {enc}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
}

async fn spawn_mock_gateway() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let hits = Arc::clone(&hits_bg);
            tokio::spawn(async move {
                let Some((method, path, auth, body)) = read_http_request(&mut stream).await else {
                    return;
                };
                hits.fetch_add(1, Ordering::SeqCst);

                if auth != format!("Bearer {TEST_TOKEN}") {
                    let err = ApiError {
                        code: ErrorCode::Unauthorized,
                        message: "bad token".into(),
                    };
                    let payload = encode_zstd_json(&err, DEFAULT_ZSTD_LEVEL).expect("encode");
                    write_response(&mut stream, "401 Unauthorized", Some("zstd"), &payload).await;
                    return;
                }

                match (method.as_str(), path.as_str()) {
                    ("GET", "/health") => {
                        let resp = HealthResponse {
                            status: "ok".into(),
                            version: "0.2.0-alpha.1".into(),
                        };
                        let payload = encode_zstd_json(&resp, DEFAULT_ZSTD_LEVEL).expect("encode");
                        write_response(&mut stream, "200 OK", Some("zstd"), &payload).await;
                    }
                    ("POST", "/extract") => {
                        let req: ExtractRequest = serde_json::from_slice(&body).expect("json");
                        if req.url.contains("forbidden") {
                            let err = ApiError {
                                code: ErrorCode::SsrfBlocked,
                                message: "blocked upstream".into(),
                            };
                            let payload = serde_json::to_vec(&err).expect("json");
                            write_response(&mut stream, "403 Forbidden", None, &payload).await;
                            return;
                        }
                        if req.url.contains("huge") {
                            let big = ExtractedPage {
                                url: req.url,
                                title: "X".repeat(8192),
                                description: None,
                                headings: vec![],
                                content: vec![],
                                links: vec![],
                            };
                            let payload =
                                encode_zstd_json(&big, DEFAULT_ZSTD_LEVEL).expect("encode");
                            write_response(&mut stream, "200 OK", Some("zstd"), &payload).await;
                            return;
                        }
                        let page = ExtractedPage {
                            url: req.url,
                            title: "Example".into(),
                            description: Some("Summary".into()),
                            headings: vec![],
                            content: vec![ContentBlock::Paragraph {
                                text: "Hello".into(),
                            }],
                            links: vec![],
                        };
                        let payload = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("encode");
                        write_response(&mut stream, "200 OK", Some("zstd"), &payload).await;
                    }
                    ("POST", "/search") => {
                        let req: SearchRequest = serde_json::from_slice(&body).expect("json");
                        let resp = SearchResponse {
                            query: req.query,
                            page: req.page,
                            engine: "mock".into(),
                            results: vec![SearchResultItem {
                                title: "Result".into(),
                                url: "https://example.org".into(),
                                snippet: "Snippet".into(),
                                domain: "example.org".into(),
                            }],
                        };
                        let payload = encode_zstd_json(&resp, DEFAULT_ZSTD_LEVEL).expect("encode");
                        write_response(&mut stream, "200 OK", Some("zstd"), &payload).await;
                    }
                    _ => write_response(&mut stream, "404 Not Found", None, b"{}").await,
                }
            });
        }
    });

    (addr, hits)
}

async fn spawn_mock_socks5(expected_auth: Option<(String, String)>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks");
    let addr = listener.local_addr().expect("addr");

    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let expected = expected_auth.clone();
            tokio::spawn(async move {
                let mut greet = [0u8; 2];
                if client.read_exact(&mut greet).await.is_err() || greet[0] != 5 {
                    return;
                }
                let mut methods = vec![0u8; greet[1] as usize];
                if client.read_exact(&mut methods).await.is_err() {
                    return;
                }

                if let Some((exp_u, exp_p)) = expected {
                    if !methods.contains(&2) {
                        let _ = client.write_all(&[5, 0xff]).await;
                        return;
                    }
                    let _ = client.write_all(&[5, 2]).await;
                    let mut ver_ulen = [0u8; 2];
                    if client.read_exact(&mut ver_ulen).await.is_err() {
                        return;
                    }
                    let mut u = vec![0u8; ver_ulen[1] as usize];
                    let _ = client.read_exact(&mut u).await;
                    let mut plen = [0u8; 1];
                    let _ = client.read_exact(&mut plen).await;
                    let mut p = vec![0u8; plen[0] as usize];
                    let _ = client.read_exact(&mut p).await;
                    if u != exp_u.as_bytes() || p != exp_p.as_bytes() {
                        let _ = client.write_all(&[1, 1]).await;
                        return;
                    }
                    let _ = client.write_all(&[1, 0]).await;
                } else {
                    let _ = client.write_all(&[5, 0]).await;
                }

                let mut req_head = [0u8; 4];
                if client.read_exact(&mut req_head).await.is_err() || req_head[1] != 1 {
                    return;
                }
                let target_host = match req_head[3] {
                    1 => {
                        let mut ip = [0u8; 4];
                        let _ = client.read_exact(&mut ip).await;
                        std::net::Ipv4Addr::from(ip).to_string()
                    }
                    3 => {
                        let mut len = [0u8; 1];
                        let _ = client.read_exact(&mut len).await;
                        let mut domain = vec![0u8; len[0] as usize];
                        let _ = client.read_exact(&mut domain).await;
                        String::from_utf8_lossy(&domain).into_owned()
                    }
                    _ => return,
                };
                let mut port_bytes = [0u8; 2];
                let _ = client.read_exact(&mut port_bytes).await;
                let port = u16::from_be_bytes(port_bytes);

                let Ok(mut upstream) = TcpStream::connect((target_host.as_str(), port)).await
                else {
                    let _ = client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    return;
                };
                let _ = client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });

    addr
}

#[tokio::test]
async fn fixed_tcp_flow_and_errors() {
    let (gw_addr, hits) = spawn_mock_gateway().await;
    let client = GatewayClient::new(GatewayClientConfig {
        transport: TunnelTransport::FixedTcp { endpoint: gw_addr },
        auth_token: Some(TEST_TOKEN.into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 1024,
        allow_loopback_target: false,
    })
    .expect("client");

    let health = client.health().await.expect("health");
    assert_eq!(health.status, "ok");

    let page = client
        .extract(&ExtractRequest {
            url: "https://example.org/page".into(),
            max_chars: None,
        })
        .await
        .expect("extract");
    assert_eq!(page.title, "Example");

    let search = client
        .search(&SearchRequest {
            query: "mewser".into(),
            page: 1,
            limit: 5,
        })
        .await
        .expect("search");
    assert_eq!(search.results.len(), 1);

    let err = client
        .extract(&ExtractRequest {
            url: "https://example.org/forbidden".into(),
            max_chars: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Gateway {
            status: 403,
            code: Some(ErrorCode::SsrfBlocked),
            ..
        }
    ));

    let err = client
        .extract(&ExtractRequest {
            url: "https://example.org/huge".into(),
            max_chars: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Proto(ProtoError::PayloadTooLarge { limit: 1024 })
    ));

    let hits_before_ssrf = hits.load(Ordering::SeqCst);
    let err = client
        .extract(&ExtractRequest {
            url: "http://127.0.0.1/secret".into(),
            max_chars: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::SsrfBlocked(_)));
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_ssrf);

    let bad_auth = GatewayClient::new(GatewayClientConfig {
        transport: TunnelTransport::FixedTcp { endpoint: gw_addr },
        auth_token: Some("wrong-token".into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 1024,
        allow_loopback_target: false,
    })
    .expect("bad auth client");
    let err = bad_auth.health().await.unwrap_err();
    assert!(matches!(
        err,
        CoreError::Gateway {
            status: 401,
            code: Some(ErrorCode::Unauthorized),
            ..
        }
    ));
}

#[tokio::test]
async fn socks5_flow_with_and_without_auth() {
    let (gw_addr, _) = spawn_mock_gateway().await;

    let socks_no_auth = spawn_mock_socks5(None).await;
    let client = GatewayClient::new(GatewayClientConfig {
        transport: TunnelTransport::Socks5 {
            proxy_addr: socks_no_auth,
            auth: None,
            gateway_endpoint: gw_addr.to_string(),
        },
        auth_token: Some(TEST_TOKEN.into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 4096,
        allow_loopback_target: false,
    })
    .expect("socks client");
    assert_eq!(client.health().await.expect("health").status, "ok");

    let socks_auth = spawn_mock_socks5(Some(("user".into(), "p@ss:1".into()))).await;
    let auth_client = GatewayClient::new(GatewayClientConfig {
        transport: TunnelTransport::Socks5 {
            proxy_addr: socks_auth,
            auth: Some(Socks5Auth {
                username: "user".into(),
                password: "p@ss:1".into(),
            }),
            gateway_endpoint: gw_addr.to_string(),
        },
        auth_token: Some(TEST_TOKEN.into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 4096,
        allow_loopback_target: false,
    })
    .expect("socks auth client");
    assert_eq!(auth_client.health().await.expect("health").status, "ok");
}
