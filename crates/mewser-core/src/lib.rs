//! Core async networking, tunnel controller, and configuration for Mewser v2.

pub mod bookmarks;
pub mod config;
pub mod dns_wire;
pub mod error;
pub mod gateway_client;
pub mod masterdns;
pub mod masterdns_config;
pub mod resolver_scanner;
pub mod security;
pub mod share_uri;

pub use bookmarks::{estimate_word_count, BookmarkMeta, BookmarkStore, MAX_BOOKMARKS};
pub use config::{
    load_config, parse_config, redact_proxy_url, save_config, ConnectionBackend, CoreConfig,
    MasterDnsProfile, Profile, Socks5Auth, TunnelTransport,
};
pub use error::CoreError;
pub use gateway_client::{
    normalize_gateway_url, validate_proxy_url, FetchMetrics, FetchedImage, GatewayClient,
    GatewayClientConfig,
};
pub use masterdns::{MasterDnsController, MasterDnsLaunchSpec, TunnelState};
pub use masterdns_config::{
    generate_client_config_toml, generate_resolvers_txt, profile_listen_endpoint,
    write_client_config_dir, TempConfigDir,
};
pub use resolver_scanner::{
    parse_resolver_list, rank_results, scan_resolvers, ParsedResolvers, ResolverResult,
    ResolverStatus, ScanCancelToken, ScanOptions, DEFAULT_CONCURRENCY, DEFAULT_MAX_ENDPOINTS,
    DEFAULT_PROBES, DEFAULT_TIMEOUT_MS, MAX_CONCURRENCY, MIN_CONCURRENCY,
};
pub use security::{is_restricted_ip, redact_secrets, sanitize_url_for_log, validate_target_url};
pub use share_uri::{
    decode_profile_uri, encode_profile_uri, generate_profile_id, ShareProfilePayload,
    SHARE_URI_PREFIX,
};
