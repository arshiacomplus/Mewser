//! Core async networking, tunnel controller, and configuration for Mewser v2.

pub mod config;
pub mod error;
pub mod gateway_client;
pub mod masterdns;
pub mod masterdns_config;
pub mod security;

pub use config::{
    load_config, save_config, CoreConfig, MasterDnsProfile, Socks5Auth, TunnelTransport,
};
pub use error::CoreError;
pub use gateway_client::{GatewayClient, GatewayClientConfig};
pub use masterdns::{MasterDnsController, MasterDnsLaunchSpec, TunnelState};
pub use masterdns_config::{
    generate_client_config_toml, generate_resolvers_txt, profile_listen_endpoint,
    write_client_config_dir, TempConfigDir,
};
pub use security::{is_restricted_ip, redact_secrets, sanitize_url_for_log, validate_target_url};
