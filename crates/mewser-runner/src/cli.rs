use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use directories::ProjectDirs;

#[derive(Debug, Parser)]
#[command(name = "mewser", version, about = "Mewser v2 local daemon runner")]
pub struct RunnerArgs {
    /// Loopback address to bind the local daemon on.
    #[arg(long, env = "MEWSER_BIND", default_value = "127.0.0.1:4041")]
    pub bind: SocketAddr,

    /// Path to the JSON configuration file.
    #[arg(long, env = "MEWSER_CONFIG")]
    pub config: Option<PathBuf>,

    /// Path to the MasterDNS client binary.
    #[arg(long, env = "MEWSER_MASTERDNS_BIN")]
    pub masterdns_bin: Option<PathBuf>,

    /// Do not automatically open the authenticated URL in the default browser.
    #[arg(long)]
    pub no_browser: bool,
}

impl RunnerArgs {
    pub fn resolved_config_path(&self) -> PathBuf {
        if let Some(path) = &self.config {
            return path.clone();
        }
        ProjectDirs::from("org", "mewser", "mewser")
            .map(|dirs| dirs.config_dir().join("config.json"))
            .unwrap_or_else(|| PathBuf::from("./mewser-config.json"))
    }
}
