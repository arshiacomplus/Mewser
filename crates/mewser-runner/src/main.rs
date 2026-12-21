mod cli;

use std::io::Write;
use std::path::Path;

use clap::Parser;
use mewser_daemon::{start_daemon, DaemonConfig};

use crate::cli::RunnerArgs;

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = RunnerArgs::parse();
    let config_path = args.resolved_config_path();
    ensure_parent_dir(&config_path)?;

    let handle = start_daemon(DaemonConfig {
        bind_addr: args.bind,
        config_path,
        masterdns_binary: args.resolved_masterdns_binary(),
        allow_loopback_target: false,
    })
    .await?;

    let bound_addr = handle.bound_addr();
    let auth_url = handle.auth_url();
    println!("Mewser daemon listening on http://{bound_addr}");
    println!("Open in browser: {auth_url}");
    let _ = std::io::stdout().flush();

    if !args.no_browser {
        if let Err(err) = open::that_detached(&auth_url) {
            eprintln!("warning: failed to open default browser: {err}");
        }
    }

    wait_for_shutdown_signal().await;
    println!("Shutting down Mewser daemon...");
    let _ = std::io::stdout().flush();
    handle.shutdown().await;
    Ok(())
}

fn ensure_parent_dir(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
async fn wait_for_shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};

    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
