//! Server-side HTML extractor and search gateway for Mewser v2.

pub mod config;
pub mod extractor;
pub mod fetcher;
pub mod image_proxy;
pub mod search;
pub mod server;
pub mod ssrf;

pub use config::{ConfigError, GatewayConfig, SearchBackend};
pub use server::build_router;
