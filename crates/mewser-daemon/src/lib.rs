//! Localhost daemon serving the embedded offline web UI and API for Mewser v2.

pub mod auth;
pub mod error;
pub mod renderer;
pub mod routes_api;
pub mod routes_bookmarks;
pub mod routes_pages;
pub mod routes_profiles;
pub mod routes_scanner;
pub mod routes_stats;
pub mod server;
pub mod state;

pub use error::DaemonError;
pub use server::{start_daemon, DaemonConfig, DaemonHandle, DEFAULT_DAEMON_BIND};
