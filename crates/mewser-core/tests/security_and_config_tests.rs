use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mewser_core::{
    is_restricted_ip, load_config, redact_secrets, sanitize_url_for_log, save_config,
    validate_target_url, CoreConfig, CoreError, GatewayClientConfig, MasterDnsProfile, Socks5Auth,
    TunnelTransport,
};

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "mewser-core-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn validates_public_and_blocks_ssrf_urls() {
    assert!(validate_target_url("https://example.org/path?a=1").is_ok());
    assert!(validate_target_url("http://93.184.216.34/").is_ok());

    for bad_scheme in [
        "ftp://example.org",
        "file:///etc/passwd",
        "javascript:alert(1)",
    ] {
        assert!(matches!(
            validate_target_url(bad_scheme),
            Err(CoreError::InvalidUrl(_))
        ));
    }

    assert!(matches!(
        validate_target_url("https://user:supersecret@example.org/"),
        Err(CoreError::InvalidUrl(_))
    ));

    for blocked in [
        "http://localhost/",
        "http://sub.localhost:8080/",
        "http://metadata.google.internal/computeMetadata/v1/",
        "http://127.0.0.1/",
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
        "http://100.64.0.1/",
        "http://100.127.255.254/",
        "http://169.254.169.254/",
        "http://0.0.0.0/",
        "http://224.0.0.1/",
        "http://[::1]/",
        "http://[fc00::1]/",
        "http://[fe80::1]/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:8.8.8.8]/",
    ] {
        assert!(
            matches!(validate_target_url(blocked), Err(CoreError::SsrfBlocked(_))),
            "expected SSRF block for {blocked}"
        );
    }
}

#[test]
fn checks_cgnat_and_public_ip_boundaries() {
    for restricted in [
        "100.64.0.0",
        "100.127.255.255",
        "127.0.0.1",
        "0.1.2.3",
        "10.255.255.255",
        "172.31.255.255",
        "192.168.0.0",
        "169.254.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fd12:3456:789a::1",
        "fe80::abcd",
        "::ffff:93.184.216.34",
    ] {
        let ip: IpAddr = restricted.parse().expect("valid ip");
        assert!(is_restricted_ip(ip), "expected restricted: {ip}");
    }

    for public in [
        "100.63.255.255",
        "100.128.0.0",
        "172.32.0.1",
        "8.8.8.8",
        "2606:2800:220:1:248:1893:25c8:1946",
    ] {
        let ip: IpAddr = public.parse().expect("valid ip");
        assert!(!is_restricted_ip(ip), "expected public: {ip}");
    }
}

#[test]
fn sanitizes_urls_and_redacts_secrets() {
    let cleaned = sanitize_url_for_log("https://alice:pw@example.org/read?token=abc&id=2#frag");
    assert_eq!(cleaned, "https://example.org/read?[REDACTED]");
    assert!(!cleaned.contains("alice"));
    assert!(!cleaned.contains("pw"));
    assert!(!cleaned.contains("abc"));
    assert_eq!(
        sanitize_url_for_log("not a url with secret"),
        "<invalid-url>"
    );

    let secrets = vec![String::new(), "top-secret-key".into(), "pw123".into()];
    let out = redact_secrets("connecting key=top-secret-key pass=pw123 ok", &secrets);
    assert_eq!(out, "connecting key=[REDACTED] pass=[REDACTED] ok");
}

#[test]
fn debug_impls_redact_secrets() {
    let auth = Socks5Auth {
        username: "u".into(),
        password: "socks-password-xyz".into(),
    };
    let profile = MasterDnsProfile {
        id: "p1".into(),
        name: "Primary".into(),
        domain: "t.example.org".into(),
        resolvers: vec!["1.1.1.1:53".into()],
        encryption_method: 1,
        encryption_key: "enc-key-secret-xyz".into(),
        transport: TunnelTransport::Socks5 {
            proxy_addr: "127.0.0.1:1080".parse::<SocketAddr>().expect("addr"),
            auth: Some(auth.clone()),
            gateway_endpoint: "127.0.0.1:8080".into(),
        },
        extra_args: vec![],
    };
    let cfg = CoreConfig {
        selected_profile_id: Some("p1".into()),
        profiles: vec![profile.clone()],
        gateway_auth_token: Some("bearer-token-xyz".into()),
        ..CoreConfig::default()
    };
    let client_cfg = GatewayClientConfig {
        transport: profile.transport.clone(),
        auth_token: Some("bearer-token-xyz".into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 1024,
        allow_loopback_target: false,
    };

    assert!(!format!("{auth:?}").contains("socks-password-xyz"));
    assert!(!format!("{profile:?}").contains("enc-key-secret-xyz"));
    assert!(!format!("{cfg:?}").contains("bearer-token-xyz"));
    assert!(!format!("{cfg:?}").contains("enc-key-secret-xyz"));
    assert!(!format!("{cfg:?}").contains("socks-password-xyz"));
    assert!(!format!("{client_cfg:?}").contains("bearer-token-xyz"));
    assert!(!format!("{client_cfg:?}").contains("socks-password-xyz"));
}

#[test]
fn config_saves_atomically_and_round_trips() {
    let dir = unique_temp_dir("config");
    let path = dir.join("config.json");
    let cfg = CoreConfig {
        selected_profile_id: Some("p1".into()),
        profiles: vec![MasterDnsProfile {
            id: "p1".into(),
            name: "Local".into(),
            domain: "t.example.org".into(),
            resolvers: vec!["9.9.9.9:53".into()],
            encryption_method: 1,
            encryption_key: "enc-secret".into(),
            transport: TunnelTransport::FixedTcp {
                endpoint: "127.0.0.1:9000".parse().expect("addr"),
            },
            extra_args: vec!["--flag".into()],
        }],
        gateway_auth_token: Some("tok-123".into()),
        timeout_secs: 15,
        max_response_bytes: 65_536,
    };

    save_config(&path, &cfg).expect("save config");
    let loaded = load_config(&path).expect("load config");
    assert_eq!(loaded, cfg);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let _ = std::fs::remove_dir_all(&dir);
}
