use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mewser_core::{
    estimate_word_count, BookmarkStore, GatewayClient, GatewayClientConfig, TunnelTransport,
};
use mewser_proto::{
    encode_zstd_json, ContentBlock, ExtractRequest, ExtractedPage, HeadingItem,
    DEFAULT_MAX_DECOMPRESSED_BYTES, DEFAULT_ZSTD_LEVEL,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-core-bm-{label}-{}-{nanos}",
        std::process::id()
    ))
}

fn sample_page(url: &str, title: &str, paragraphs: usize) -> ExtractedPage {
    let mut content = vec![ContentBlock::Heading {
        level: 2,
        text: "Overview".into(),
    }];
    for i in 0..paragraphs {
        content.push(ContentBlock::Paragraph {
            text: format!(
                "Paragraph {i}: Resilient text-first browsing compresses repeated structured prose well with zstandard over constrained links."
            ),
        });
    }
    ExtractedPage {
        url: url.into(),
        title: title.into(),
        description: Some("Sample article".into()),
        headings: vec![HeadingItem {
            level: 2,
            text: "Overview".into(),
        }],
        content,
        links: vec![],
    }
}

#[test]
fn bookmark_store_saves_dedups_orders_guards_and_deletes() {
    let dir = unique_temp_dir("store");
    let store = BookmarkStore::new(dir.clone());

    let p1 = sample_page("https://example.org/a", "First Article", 2);
    let m1 = store.save_article(&p1).expect("save first");
    assert_eq!(m1.host, "example.org");
    assert_eq!(m1.word_count, estimate_word_count(&p1));

    // Re-saving same URL deduplicates and updates title while preserving ID
    let mut p1_updated = p1.clone();
    p1_updated.title = "First Article (Updated)".into();
    let m1_dup = store.save_article(&p1_updated).expect("dedup save");
    assert_eq!(m1_dup.id, m1.id);
    assert_eq!(m1_dup.title, "First Article (Updated)");
    assert_eq!(store.list().expect("list").len(), 1);

    // Second article with distinct URL
    let p2 = sample_page("https://rust-lang.org/learn", "Learn Rust", 3);
    let m2 = store.save_article(&p2).expect("save second");
    let list = store.list().expect("list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, m2.id); // newest first

    // Load offline article
    let loaded = store
        .get_article(&m1.id)
        .expect("get")
        .expect("article exists");
    assert_eq!(loaded.title, "First Article (Updated)");

    // Path-traversal IDs are rejected safely
    assert!(store.get_article("../index").expect("traversal").is_none());
    assert!(!store.delete("../index").expect("del traversal"));

    // Delete removes metadata and file
    assert!(store.delete(&m1.id).expect("delete m1"));
    assert!(!store.delete(&m1.id).expect("delete again"));
    assert!(store.get_article(&m1.id).expect("gone").is_none());
    assert_eq!(store.list().expect("after delete").len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fetch_metrics_accounts_for_wire_vs_raw_zstd_bytes() {
    let page = sample_page("https://example.org/big", "Compression Test", 25);
    let raw_expected = serde_json::to_vec(&page).expect("raw json").len() as u64;
    let compressed = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("zstd");
    let wire_expected = compressed.len() as u64;
    assert!(wire_expected < raw_expected);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: zstd\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                compressed.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&compressed).await;
            let _ = stream.shutdown().await;
        }
    });

    let client = GatewayClient::new(GatewayClientConfig {
        transport: TunnelTransport::FixedTcp { endpoint: addr },
        auth_token: None,
        timeout: Duration::from_secs(5),
        max_response_bytes: DEFAULT_MAX_DECOMPRESSED_BYTES,
        allow_loopback_target: true,
    })
    .expect("client");

    let (got, metrics) = client
        .extract_with_metrics(&ExtractRequest {
            url: "https://example.org/big".into(),
            max_chars: None,
        })
        .await
        .expect("extract");

    assert_eq!(got.title, "Compression Test");
    assert_eq!(metrics.wire_bytes, wire_expected);
    assert_eq!(metrics.raw_bytes, raw_expected);
    assert!(metrics.wire_bytes < metrics.raw_bytes);
}
