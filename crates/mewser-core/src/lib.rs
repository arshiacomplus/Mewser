//! Core async networking, tunnel controller, and configuration for Mewser v2.

pub mod config;
pub mod error;
pub mod gateway_client;
pub mod masterdns;
pub mod masterdns_config;
pub mod security;
pub mod share_uri;

pub use config::{
    load_config, parse_config, redact_proxy_url, save_config, ConnectionBackend, CoreConfig,
    MasterDnsProfile, Profile, Socks5Auth, TunnelTransport,
};
pub use error::CoreError;
pub use gateway_client::{
    normalize_gateway_url, validate_proxy_url, GatewayClient, GatewayClientConfig,
};
pub use masterdns::{MasterDnsController, MasterDnsLaunchSpec, TunnelState};
pub use masterdns_config::{
    generate_client_config_toml, generate_resolvers_txt, profile_listen_endpoint,
    write_client_config_dir, TempConfigDir,
};
pub use security::{is_restricted_ip, redact_secrets, sanitize_url_for_log, validate_target_url};
pub use share_uri::{
    decode_profile_uri, encode_profile_uri, generate_profile_id, ShareProfilePayload,
    SHARE_URI_PREFIX,
};
