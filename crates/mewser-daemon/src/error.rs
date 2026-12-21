use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mewser_core::CoreError;
use mewser_proto::{ApiError, ErrorCode};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("daemon bind address must be loopback, got {0}")]
    NonLoopbackBind(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("I/O error: {0}")]
    Io(String),
}

impl DaemonError {
    pub fn status_code(&self) -> StatusCode {
        match self {
            Self::NonLoopbackBind(_) | Self::BadRequest(_) | Self::Config(_) => {
                StatusCode::BAD_REQUEST
            }
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Core(CoreError::InvalidUrl(_)) => StatusCode::BAD_REQUEST,
            Self::Core(CoreError::SsrfBlocked(_)) => StatusCode::FORBIDDEN,
            Self::Core(CoreError::Gateway { status, .. }) => {
                StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY)
            }
            Self::Core(_) => StatusCode::BAD_GATEWAY,
            Self::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::Unauthorized => ErrorCode::Unauthorized,
            Self::Forbidden(_) | Self::Core(CoreError::SsrfBlocked(_)) => ErrorCode::SsrfBlocked,
            Self::BadRequest(_) | Self::Core(CoreError::InvalidUrl(_)) => ErrorCode::InvalidUrl,
            Self::Core(CoreError::Gateway { code: Some(c), .. }) => *c,
            Self::Core(_) => ErrorCode::UpstreamFailed,
            _ => ErrorCode::Internal,
        }
    }
}

impl IntoResponse for DaemonError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        let body = ApiError {
            code: self.error_code(),
            message: self.to_string(),
        };
        (status, Json(body)).into_response()
    }
}
