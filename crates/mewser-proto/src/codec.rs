use std::io::Read;

use serde::{de::DeserializeOwned, Serialize};

use crate::error::ProtoError;

pub const CONTENT_ENCODING_ZSTD: &str = "zstd";
pub const DEFAULT_ZSTD_LEVEL: i32 = 3;
pub const DEFAULT_MAX_DECOMPRESSED_BYTES: usize = 4 * 1024 * 1024;

pub fn encode_zstd_json<T: Serialize>(value: &T, level: i32) -> Result<Vec<u8>, ProtoError> {
    let json = serde_json::to_vec(value).map_err(|e| ProtoError::Serialization(e.to_string()))?;
    zstd::stream::encode_all(json.as_slice(), level)
        .map_err(|e| ProtoError::Compression(e.to_string()))
}

pub fn decode_zstd_json<T: DeserializeOwned>(
    compressed: &[u8],
    max_decompressed_bytes: usize,
) -> Result<T, ProtoError> {
    let decoder = zstd::stream::read::Decoder::new(compressed)
        .map_err(|e| ProtoError::Decompression(e.to_string()))?;
    let mut limited = decoder.take((max_decompressed_bytes as u64).saturating_add(1));
    let mut buf = Vec::new();
    limited
        .read_to_end(&mut buf)
        .map_err(|e| ProtoError::Decompression(e.to_string()))?;

    if buf.len() > max_decompressed_bytes {
        return Err(ProtoError::PayloadTooLarge {
            limit: max_decompressed_bytes,
        });
    }

    serde_json::from_slice(&buf).map_err(|e| ProtoError::Serialization(e.to_string()))
}
