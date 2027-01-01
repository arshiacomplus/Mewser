use std::path::PathBuf;
use std::time::Duration;

use mewser_core::{
    generate_client_config_toml, write_client_config_dir, CoreError, MasterDnsController,
    MasterDnsLaunchSpec, MasterDnsProfile, Socks5Auth, TunnelState, TunnelTransport,
};
use tokio::net::TcpListener;

async fn unused_loopback_addr() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    listener.local_addr().expect("addr")
}

#[tokio::test]
async fn transitions_to_failed_for_missing_binary() {
    let controller = MasterDnsController::new();
    let rx = controller.subscribe_state();
    assert_eq!(controller.current_state(), TunnelState::Disconnected);

    let err = controller
        .start(MasterDnsLaunchSpec {
            binary_path: PathBuf::from("/nonexistent/mewser-masterdns-binary"),
            args: vec![],
            listen_endpoint: unused_loopback_addr().await,
            ready_timeout: Duration::from_millis(300),
            secrets_to_redact: vec![],
        })
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Tunnel(_)));

    assert!(matches!(controller.current_state(), TunnelState::Failed(_)));
    assert!(rx.has_changed().expect("watch open"));
    assert!(matches!(rx.borrow().clone(), TunnelState::Failed(_)));
}

#[cfg(unix)]
#[tokio::test]
async fn streams_redacted_logs_and_stops_cleanly() {
    let controller = MasterDnsController::new();
    let mut logs = controller.subscribe_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let endpoint = controller
        .start(MasterDnsLaunchSpec {
            binary_path: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "echo starting key=my-secret-key; sleep 30".into(),
            ],
            listen_endpoint: addr,
            ready_timeout: Duration::from_secs(2),
            secrets_to_redact: vec!["my-secret-key".into()],
        })
        .await
        .expect("start dummy");
    assert_eq!(endpoint, addr);
    assert_eq!(
        controller.current_state(),
        TunnelState::Connected { endpoint: addr }
    );

    let line = tokio::time::timeout(Duration::from_secs(2), logs.recv())
        .await
        .expect("log timeout")
        .expect("log line");
    assert!(line.contains("[REDACTED]"), "got line: {line}");
    assert!(!line.contains("my-secret-key"), "secret leaked: {line}");

    controller.stop().await.expect("stop");
    assert_eq!(controller.current_state(), TunnelState::Disconnected);
    drop(listener);
}

#[cfg(unix)]
#[tokio::test]
async fn fails_when_process_exits_before_ready() {
    let controller = MasterDnsController::new();
    let err = controller
        .start(MasterDnsLaunchSpec {
            binary_path: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exit 7".into()],
            listen_endpoint: unused_loopback_addr().await,
            ready_timeout: Duration::from_secs(2),
            secrets_to_redact: vec![],
        })
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Tunnel(_)));
    assert!(matches!(controller.current_state(), TunnelState::Failed(_)));
}

#[test]
fn profile_encryption_method_defaults_for_legacy_configs() {
    let json = r#"{
        "id": "legacy",
        "name": "Legacy",
        "domain": "t.example.org",
        "resolvers": ["1.1.1.1:53"],
        "encryption_key": "secret",
        "transport": { "type": "fixed_tcp", "endpoint": "127.0.0.1:4040" }
    }"#;
    let profile: MasterDnsProfile = serde_json::from_str(json).expect("deserialize legacy");
    assert_eq!(profile.encryption_method, 1);
}

#[test]
fn generates_private_client_config_dir_and_cleans_up_on_drop() {
    let profile = MasterDnsProfile {
        id: "p1".into(),
        name: "Socks".into(),
        domain: "v.example.org".into(),
        resolvers: vec!["1.1.1.1:53".into(), "8.8.8.8".into()],
        encryption_method: 5,
        encryption_key: "key\"with\\chars".into(),
        transport: TunnelTransport::Socks5 {
            proxy_addr: "127.0.0.1:18000".parse().expect("addr"),
            auth: Some(Socks5Auth {
                username: "u1".into(),
                password: "pw".into(),
            }),
            gateway_endpoint: "127.0.0.1:4040".into(),
        },
        extra_args: vec![],
    };

    let custom_base =
        std::env::temp_dir().join(format!("mewser-custom-base-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&custom_base);
    let temp = write_client_config_dir(&profile, Some(&custom_base)).expect("write config dir");
    let dir_path = temp.dir().to_path_buf();
    assert!(dir_path.exists());
    assert!(dir_path.starts_with(&custom_base));

    let toml = std::fs::read_to_string(&temp.config_path).expect("read toml");
    assert!(toml.contains(r#"DOMAINS = ["v.example.org"]"#));
    assert!(toml.contains("DATA_ENCRYPTION_METHOD = 5"));
    assert!(toml.contains(r#"ENCRYPTION_KEY = "key\"with\\chars""#));
    assert!(toml.contains(r#"PROTOCOL_TYPE = "SOCKS5""#));
    assert!(toml.contains(r#"LISTEN_IP = "127.0.0.1""#));
    assert!(toml.contains("LISTEN_PORT = 18000"));
    assert!(toml.contains("SOCKS5_AUTH = true"));
    assert!(toml.contains("INTERACTIVE_STATS_ENABLED = false"));
    assert!(toml.contains("AUTO_SAVE_RANKED_RESOLVERS = false"));

    let resolvers = std::fs::read_to_string(&temp.resolvers_path).expect("read resolvers");
    assert_eq!(resolvers, "1.1.1.1:53\n8.8.8.8\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&dir_path)
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        let cfg_mode = std::fs::metadata(&temp.config_path)
            .expect("cfg meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(cfg_mode, 0o600);
    }

    drop(temp);
    assert!(
        !dir_path.exists(),
        "temp config dir should be removed on drop"
    );
    let _ = std::fs::remove_dir_all(&custom_base);
}

#[test]
fn fixed_tcp_generates_tcp_client_config_toml() {
    let profile = MasterDnsProfile {
        id: "tcp1".into(),
        name: "Fixed TCP".into(),
        domain: "t.example.org".into(),
        resolvers: vec!["1.1.1.1:53".into()],
        encryption_method: 1,
        encryption_key: "secret-key".into(),
        transport: TunnelTransport::FixedTcp {
            endpoint: "127.0.0.1:4040".parse().expect("addr"),
        },
        extra_args: vec![],
    };

    let toml = generate_client_config_toml(&profile).expect("generate toml");
    assert!(toml.contains(r#"PROTOCOL_TYPE = "TCP""#));
    assert!(toml.contains(r#"LISTEN_IP = "127.0.0.1""#));
    assert!(toml.contains("LISTEN_PORT = 4040"));
}

#[cfg(unix)]
#[tokio::test]
async fn start_profile_passes_config_and_cleans_up_on_stop() {
    let controller = MasterDnsController::new();
    let mut logs = controller.subscribe_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let profile = MasterDnsProfile {
        id: "p1".into(),
        name: "Fixed".into(),
        domain: "v.example.org".into(),
        resolvers: vec!["8.8.8.8:53".into()],
        encryption_method: 2,
        encryption_key: "super-secret-profile-key".into(),
        transport: TunnelTransport::FixedTcp { endpoint: addr },
        extra_args: vec![],
    };

    let script_dir = std::env::temp_dir().join(format!("mewser-sh-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&script_dir);
    let script = script_dir.join("fake-mdns.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"CFG=$2 RES=$4 KEY=super-secret-profile-key\"\nsleep 30\n",
    )
    .expect("write script");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
    }

    let endpoint = controller
        .start_profile(script, &profile, Duration::from_secs(2), &[], None)
        .await
        .expect("start_profile");
    assert_eq!(endpoint, addr);

    let line = tokio::time::timeout(Duration::from_secs(2), logs.recv())
        .await
        .expect("log timeout")
        .expect("log line");
    assert!(!line.contains("super-secret-profile-key"), "leaked: {line}");
    let cfg_path = line
        .split_whitespace()
        .find_map(|p| p.strip_prefix("CFG="))
        .expect("CFG= in log");
    let cfg_dir = PathBuf::from(cfg_path)
        .parent()
        .expect("cfg parent")
        .to_path_buf();
    assert!(cfg_dir.exists());

    controller.stop().await.expect("stop");
    assert!(!cfg_dir.exists(), "temp dir should be removed on stop");

    drop(listener);
    let _ = std::fs::remove_dir_all(&script_dir);
}
