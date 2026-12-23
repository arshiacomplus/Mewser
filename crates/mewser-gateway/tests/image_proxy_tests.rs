use std::io::Cursor;
use std::net::SocketAddr;

use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use image::{ImageFormat, Rgba, RgbaImage};
use mewser_gateway::image_proxy::MAX_IMAGE_RAW_BYTES;
use mewser_gateway::{build_router, GatewayConfig};
use mewser_proto::{ApiError, ErrorCode};
use tokio::net::TcpListener;

const TOKEN: &str = "img-test-token";

fn make_test_png(width: u32, height: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(width, height);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let a = if x < width / 4 { 0 } else { 255 };
        *px = Rgba([(x % 256) as u8, (y % 256) as u8, 180, a]);
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode png");
    out
}

async fn spawn_router(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

async fn spawn_image_origin() -> (SocketAddr, usize) {
    let png = make_test_png(900, 450);
    let png_len = png.len();
    let app = Router::new()
        .route(
            "/wide.png",
            get(move || {
                let body = png.clone();
                async move { ([(CONTENT_TYPE, "image/png")], body) }
            }),
        )
        .route(
            "/not-an-image",
            get(|| async { ([(CONTENT_TYPE, "text/plain")], b"hello world".to_vec()) }),
        )
        .route(
            "/huge",
            get(|| async {
                let big = vec![0u8; MAX_IMAGE_RAW_BYTES + 1024];
                ([(CONTENT_TYPE, "image/png")], big)
            }),
        );
    let addr = spawn_router(app).await;
    (addr, png_len)
}

#[tokio::test]
async fn image_endpoint_auth_ssrf_transcode_and_guards() {
    let (origin_addr, png_len) = spawn_image_origin().await;

    let gw_addr = spawn_router(build_router(GatewayConfig {
        auth_token: Some(TOKEN.into()),
        allow_loopback_for_testing: true,
        ..GatewayConfig::default()
    }))
    .await;

    let strict_gw = spawn_router(build_router(GatewayConfig {
        auth_token: Some(TOKEN.into()),
        allow_loopback_for_testing: false,
        ..GatewayConfig::default()
    }))
    .await;

    let client = reqwest::Client::new();

    // Missing auth -> 401
    let resp = client
        .get(format!(
            "http://{gw_addr}/image?url=http://{origin_addr}/wide.png"
        ))
        .send()
        .await
        .expect("unauth");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // SSRF loopback blocked when strict
    let resp = client
        .get(format!(
            "http://{strict_gw}/image?url=http://127.0.0.1:8080/secret.png"
        ))
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .send()
        .await
        .expect("ssrf");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let err: ApiError = serde_json::from_slice(&resp.bytes().await.expect("bytes")).expect("json");
    assert_eq!(err.code, ErrorCode::SsrfBlocked);

    // Valid PNG -> downscaled JPEG with exact headers
    let resp = client
        .get(format!(
            "http://{gw_addr}/image?url=http://{origin_addr}/wide.png&max_width=320&quality=50"
        ))
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .send()
        .await
        .expect("transcode");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/jpeg")
    );
    let orig_hdr: usize = resp
        .headers()
        .get("x-original-bytes")
        .and_then(|v| v.to_str().ok())
        .expect("x-original-bytes")
        .parse()
        .expect("usize");
    let comp_hdr: usize = resp
        .headers()
        .get("x-compressed-bytes")
        .and_then(|v| v.to_str().ok())
        .expect("x-compressed-bytes")
        .parse()
        .expect("usize");
    let jpeg = resp.bytes().await.expect("jpeg bytes");
    assert_eq!(orig_hdr, png_len);
    assert_eq!(comp_hdr, jpeg.len());

    let decoded = image::load_from_memory(&jpeg).expect("valid jpeg");
    assert_eq!(decoded.width(), 320);
    assert_eq!(decoded.height(), 160);

    // Invalid image data -> 502 Bad Gateway
    let resp = client
        .get(format!(
            "http://{gw_addr}/image?url=http://{origin_addr}/not-an-image"
        ))
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .send()
        .await
        .expect("invalid");
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);

    // Oversized raw body -> 413 Payload Too Large
    let resp = client
        .get(format!(
            "http://{gw_addr}/image?url=http://{origin_addr}/huge"
        ))
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .send()
        .await
        .expect("huge");
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
