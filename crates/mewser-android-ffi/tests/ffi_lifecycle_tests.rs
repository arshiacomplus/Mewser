use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mewser_android::runtime::{
    current_auth_url, is_running, mint_auth_url, start_embedded_daemon, stop_embedded_daemon,
};
use reqwest::header::SET_COOKIE;
use reqwest::StatusCode;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-android-ffi-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn embedded_daemon_lifecycle_is_idempotent_and_restartable() {
    let dir = unique_temp_dir("lifecycle");
    let config_path = dir.join("config.json");

    // Ensure clean starting state even if another test ran first.
    stop_embedded_daemon().expect("clean stop");
    assert!(!is_running());
    assert_eq!(current_auth_url(), None);

    let auth_url = start_embedded_daemon("127.0.0.1:0", config_path.clone(), None)
        .expect("start embedded daemon");
    assert!(is_running());
    assert_eq!(current_auth_url().as_deref(), Some(auth_url.as_str()));
    assert!(auth_url.starts_with("http://127.0.0.1:"));

    // Second start is idempotent and returns the same auth URL.
    let auth_url_again =
        start_embedded_daemon("127.0.0.1:0", config_path.clone(), None).expect("idempotent start");
    assert_eq!(auth_url_again, auth_url);

    // Verify the live daemon responds with 303 + mewser_session= cookie.
    let check_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("check runtime");
    check_rt.block_on(async {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .expect("client");
        let resp = client.get(&auth_url).send().await.expect("GET auth_url");
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        let cookie = resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("Set-Cookie header");
        assert!(cookie.contains("mewser_session="), "cookie: {cookie}");

        // Reusing the consumed bootstrap URL fails with 401.
        let reused = client.get(&auth_url).send().await.expect("reused auth_url");
        assert_eq!(reused.status(), StatusCode::UNAUTHORIZED);

        // Minting a fresh bootstrap URL succeeds once and rejects reuse.
        let minted_url = mint_auth_url().expect("mint fresh auth_url");
        assert_ne!(minted_url, auth_url);
        let minted_resp = client
            .get(&minted_url)
            .send()
            .await
            .expect("GET minted_url");
        assert_eq!(minted_resp.status(), StatusCode::SEE_OTHER);
        let minted_cookie = minted_resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("minted Set-Cookie header");
        assert!(
            minted_cookie.contains("mewser_session="),
            "cookie: {minted_cookie}"
        );
        let minted_reused = client
            .get(&minted_url)
            .send()
            .await
            .expect("reused minted_url");
        assert_eq!(minted_reused.status(), StatusCode::UNAUTHORIZED);
    });

    // Clean stop and verify restart works cleanly.
    stop_embedded_daemon().expect("stop daemon");
    assert!(!is_running());
    assert_eq!(current_auth_url(), None);
    assert_eq!(mint_auth_url(), None);

    let restarted_url =
        start_embedded_daemon("127.0.0.1:0", config_path, None).expect("restart daemon");
    assert!(is_running());
    assert_ne!(restarted_url, auth_url);

    stop_embedded_daemon().expect("final stop");
    assert!(!is_running());
    let _ = std::fs::remove_dir_all(&dir);
}
