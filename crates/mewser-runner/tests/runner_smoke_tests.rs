use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::SET_COOKIE;
use reqwest::StatusCode;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const AUTH_URL_PREFIX: &str = "Open in browser: ";

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-runner-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[tokio::test]
async fn runner_starts_prints_auth_url_and_serves_redirect() {
    let dir = unique_temp_dir("smoke");
    let config_path = dir.join("config.json");

    let mut child = Command::new(env!("CARGO_BIN_EXE_mewser"))
        .args([
            "--bind",
            "127.0.0.1:0",
            "--config",
            config_path.to_str().expect("utf8 path"),
            "--no-browser",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn mewser runner");

    let stdout = child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();

    let auth_url = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(line) = lines.next_line().await.expect("read stdout") {
            if let Some(url) = line.strip_prefix(AUTH_URL_PREFIX) {
                return url.trim().to_string();
            }
        }
        panic!("runner exited without printing auth URL");
    })
    .await
    .expect("timed out waiting for auth URL");

    assert!(auth_url.starts_with("http://127.0.0.1:"), "url: {auth_url}");

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client");
    let resp = client.get(&auth_url).send().await.expect("GET auth URL");
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let set_cookie = resp
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header");
    assert!(
        set_cookie.contains("mewser_session="),
        "unexpected cookie: {set_cookie}"
    );

    #[cfg(unix)]
    {
        let pid = child.id().expect("child pid");
        let status = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .expect("send SIGTERM");
        assert!(status.success(), "kill -TERM failed");
        let exit = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("timed out waiting for graceful shutdown")
            .expect("wait child");
        assert!(exit.success(), "expected clean exit, got {exit}");
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn runner_rejects_non_loopback_bind() {
    let dir = unique_temp_dir("non-loopback");
    let config_path = dir.join("config.json");

    let output = Command::new(env!("CARGO_BIN_EXE_mewser"))
        .args([
            "--bind",
            "0.0.0.0:4041",
            "--config",
            config_path.to_str().expect("utf8 path"),
            "--no-browser",
        ])
        .output()
        .await
        .expect("run mewser");

    assert!(!output.status.success(), "expected non-zero exit status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.to_ascii_lowercase().contains("loopback"),
        "expected loopback error in stderr, got: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
