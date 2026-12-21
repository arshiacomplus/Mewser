//! Core async networking, tunnel controller, and configuration for Mewser v2.

pub mod config;
pub mod error;
pub mod gateway_client;
pub mod masterdns;
pub mod security;

pub use config::{
    load_config, save_config, CoreConfig, MasterDnsProfile, Socks5Auth, TunnelTransport,
};
pub use error::CoreError;
pub use gateway_client::{GatewayClient, GatewayClientConfig};
pub use masterdns::{MasterDnsController, MasterDnsLaunchSpec, TunnelState};
pub use security::{is_restricted_ip, redact_secrets, sanitize_url_for_log, validate_target_url};
