//! Shared protocol types and zstd JSON codec for Mewser v2.

pub mod codec;
pub mod error;
pub mod extract;
pub mod search;

use serde::{Deserialize, Serialize};

pub use codec::{
    decode_zstd_json, encode_zstd_json, CONTENT_ENCODING_ZSTD, DEFAULT_MAX_DECOMPRESSED_BYTES,
    DEFAULT_ZSTD_LEVEL,
};
pub use error::{ApiError, ErrorCode, ProtoError};
pub use extract::{ContentBlock, ExtractRequest, ExtractedPage, HeadingItem, LinkItem};
pub use search::{SearchRequest, SearchResponse, SearchResultItem};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}
