use mewser_proto::{
    decode_zstd_json, encode_zstd_json, ApiError, ContentBlock, ErrorCode, ExtractRequest,
    ExtractedPage, HeadingItem, HealthResponse, LinkItem, ProtoError, SearchRequest,
    SearchResponse, SearchResultItem, DEFAULT_MAX_DECOMPRESSED_BYTES, DEFAULT_ZSTD_LEVEL,
};
use serde::{de::DeserializeOwned, Serialize};

fn round_trip<T>(value: &T) -> T
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_vec(value).expect("json serialize");
    let from_json: T = serde_json::from_slice(&json).expect("json deserialize");
    assert_eq!(&from_json, value);

    let compressed = encode_zstd_json(value, DEFAULT_ZSTD_LEVEL).expect("zstd encode");
    decode_zstd_json(&compressed, DEFAULT_MAX_DECOMPRESSED_BYTES).expect("zstd decode")
}

fn sample_page() -> ExtractedPage {
    let paragraph = "Resilient text extraction strips unnecessary scripts and media so pages \
                     remain readable across constrained DNS tunnels. "
        .repeat(6);
    ExtractedPage {
        url: "https://example.org/article".into(),
        title: "Resilient Browsing Overview".into(),
        description: Some("Notes on text-first extraction over slow links.".into()),
        headings: vec![
            HeadingItem {
                level: 1,
                text: "Overview".into(),
            },
            HeadingItem {
                level: 2,
                text: "Transport".into(),
            },
        ],
        content: vec![
            ContentBlock::Heading {
                level: 1,
                text: "Overview".into(),
            },
            ContentBlock::Paragraph {
                text: paragraph.clone(),
            },
            ContentBlock::List {
                items: vec!["Low bandwidth".into(), "Deterministic JSON".into()],
            },
            ContentBlock::Quote {
                text: "Simple protocols survive unreliable networks.".into(),
            },
            ContentBlock::CodeBlock {
                text: "GET /extract HTTP/1.1".into(),
            },
            ContentBlock::ImagePlaceholder {
                alt: Some("Architecture diagram".into()),
                src: "https://example.org/diagram.png".into(),
            },
            ContentBlock::Paragraph {
                text: paragraph.clone(),
            },
            ContentBlock::Paragraph { text: paragraph },
        ],
        links: vec![LinkItem {
            text: "Reference".into(),
            href: "https://example.org/ref".into(),
        }],
    }
}

#[test]
fn round_trips_extract_types() {
    let req = ExtractRequest {
        url: "https://example.org".into(),
        max_chars: Some(20_000),
    };
    assert_eq!(round_trip(&req), req);

    let minimal: ExtractRequest =
        serde_json::from_str(r#"{"url":"https://example.org"}"#).expect("default max_chars");
    assert_eq!(minimal.max_chars, None);

    let page = sample_page();
    assert_eq!(round_trip(&page), page);

    let tagged: serde_json::Value = serde_json::to_value(ContentBlock::ImagePlaceholder {
        alt: None,
        src: "https://example.org/a.png".into(),
    })
    .expect("serialize block");
    assert_eq!(tagged["type"], "image_placeholder");
}

#[test]
fn round_trips_search_types_and_defaults() {
    let req = SearchRequest {
        query: "rust zstd".into(),
        page: 2,
        limit: 5,
    };
    assert_eq!(round_trip(&req), req);

    let with_defaults: SearchRequest =
        serde_json::from_str(r#"{"query":"mewser"}"#).expect("default search fields");
    assert_eq!(with_defaults.page, 1);
    assert_eq!(with_defaults.limit, 10);

    let resp = SearchResponse {
        query: "rust zstd".into(),
        page: 2,
        engine: "duckduckgo".into(),
        results: vec![SearchResultItem {
            title: "zstd crate".into(),
            url: "https://crates.io/crates/zstd".into(),
            snippet: "Binding for the zstd compression library.".into(),
            domain: "crates.io".into(),
        }],
    };
    assert_eq!(round_trip(&resp), resp);
}

#[test]
fn round_trips_api_error_and_health() {
    for code in [
        ErrorCode::InvalidUrl,
        ErrorCode::SsrfBlocked,
        ErrorCode::Unauthorized,
        ErrorCode::UpstreamFailed,
        ErrorCode::SearchFailed,
        ErrorCode::PayloadTooLarge,
        ErrorCode::Internal,
    ] {
        let err = ApiError {
            code,
            message: "detail".into(),
        };
        assert_eq!(round_trip(&err), err);
    }

    let json = serde_json::to_value(ErrorCode::SsrfBlocked).expect("serialize code");
    assert_eq!(json, "ssrf_blocked");

    let health = HealthResponse {
        status: "ok".into(),
        version: "0.2.0-alpha.1".into(),
    };
    assert_eq!(round_trip(&health), health);
}

#[test]
fn zstd_shrinks_realistic_extracted_page() {
    let page = sample_page();
    let raw = serde_json::to_vec(&page).expect("json encode");
    let compressed = encode_zstd_json(&page, DEFAULT_ZSTD_LEVEL).expect("zstd encode");
    assert!(
        compressed.len() * 2 < raw.len(),
        "expected >50% shrink: compressed={} raw={}",
        compressed.len(),
        raw.len()
    );
}

#[test]
fn rejects_decompression_bomb() {
    let huge = "A".repeat(128 * 1024);
    let compressed = encode_zstd_json(&huge, DEFAULT_ZSTD_LEVEL).expect("zstd encode");
    assert!(compressed.len() < 1024, "payload should compress tightly");

    let limit = 1024;
    let err = decode_zstd_json::<String>(&compressed, limit).unwrap_err();
    assert_eq!(err, ProtoError::PayloadTooLarge { limit });
}

#[test]
fn accepts_payload_at_exact_byte_limit() {
    let value = "hello".to_string();
    let raw = serde_json::to_vec(&value).expect("json encode");
    let compressed = encode_zstd_json(&value, DEFAULT_ZSTD_LEVEL).expect("zstd encode");

    let decoded: String = decode_zstd_json(&compressed, raw.len()).expect("exact limit ok");
    assert_eq!(decoded, value);

    let err = decode_zstd_json::<String>(&compressed, raw.len() - 1).unwrap_err();
    assert_eq!(
        err,
        ProtoError::PayloadTooLarge {
            limit: raw.len() - 1
        }
    );
}

#[test]
fn rejects_corrupt_zstd_bytes() {
    let corrupt = b"\x28\xb5\x2f\xfdnot-a-valid-frame";
    let err = decode_zstd_json::<HealthResponse>(corrupt, 1024).unwrap_err();
    assert!(matches!(err, ProtoError::Decompression(_)), "got {err:?}");
}
