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
pub use extract::{
    clamp_image_max_width, clamp_image_quality, ContentBlock, ExtractRequest, ExtractedPage,
    HeadingItem, ImageRequest, LinkItem, DEFAULT_IMAGE_MAX_WIDTH, DEFAULT_IMAGE_QUALITY,
    MAX_IMAGE_MAX_WIDTH, MAX_IMAGE_QUALITY, MIN_IMAGE_MAX_WIDTH, MIN_IMAGE_QUALITY,
};
pub use search::{SearchRequest, SearchResponse, SearchResultItem};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}
