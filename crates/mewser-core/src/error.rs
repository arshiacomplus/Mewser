use mewser_proto::{ErrorCode, ProtoError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("SSRF blocked: {0}")]
    SsrfBlocked(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("tunnel error: {0}")]
    Tunnel(String),
    #[error("gateway error ({status}): {message}")]
    Gateway {
        status: u16,
        code: Option<ErrorCode>,
        message: String,
    },
    #[error(transparent)]
    Proto(#[from] ProtoError),
    #[error("I/O error: {0}")]
    Io(String),
}
