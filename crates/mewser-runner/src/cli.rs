use std::net::SocketAddr;
use std::path::{Path, PathBuf};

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

    pub fn resolved_masterdns_binary(&self) -> Option<PathBuf> {
        if let Some(path) = &self.masterdns_bin {
            return Some(path.clone());
        }

        let client_name = if cfg!(windows) {
            "masterdns-client.exe"
        } else {
            "masterdns-client"
        };

        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(client_name);
                if is_executable_file(&sibling) {
                    return Some(sibling);
                }
            }
        }

        if let Some(dirs) = ProjectDirs::from("org", "mewser", "mewser") {
            let data_bin = dirs.data_local_dir().join("bin").join(client_name);
            if is_executable_file(&data_bin) {
                return Some(data_bin);
            }
        }

        if let Some(path_var) = std::env::var_os("PATH") {
            let candidates: &[&str] = if cfg!(windows) {
                &["masterdns-client.exe", "masterdns.exe"]
            } else {
                &["masterdns-client", "masterdns"]
            };
            for dir in std::env::split_paths(&path_var) {
                for name in candidates {
                    let candidate = dir.join(name);
                    if is_executable_file(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }

        None
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
