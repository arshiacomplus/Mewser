use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mewser_core::{
    decode_profile_uri, encode_profile_uri, is_restricted_ip, load_config, normalize_gateway_url,
    parse_config, redact_proxy_url, redact_secrets, sanitize_url_for_log, save_config,
    validate_proxy_url, validate_target_url, ConnectionBackend, CoreConfig, CoreError,
    GatewayClientConfig, Profile, Socks5Auth, TunnelTransport, SHARE_URI_PREFIX,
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
    let transport = TunnelTransport::Socks5 {
        proxy_addr: "127.0.0.1:1080".parse::<SocketAddr>().expect("addr"),
        auth: Some(auth.clone()),
        gateway_endpoint: "127.0.0.1:8080".into(),
    };
    let mdns_profile = Profile {
        id: "p1".into(),
        name: "Primary".into(),
        backend: ConnectionBackend::MasterDns {
            domain: "t.example.org".into(),
            resolvers: vec!["1.1.1.1:53".into()],
            encryption_method: 1,
            encryption_key: "enc-key-secret-xyz".into(),
            transport: transport.clone(),
            extra_args: vec![],
        },
        gateway_auth_token: Some("profile-token-xyz".into()),
    };
    let proxy_profile = Profile {
        id: "p2".into(),
        name: "Proxy".into(),
        backend: ConnectionBackend::CustomProxy {
            proxy_url: "socks5h://alice:proxy-pass-xyz@127.0.0.1:1080".into(),
            gateway_endpoint: "https://gw.example.org".into(),
        },
        gateway_auth_token: Some("proxy-gw-tok-xyz".into()),
    };
    let cfg = CoreConfig {
        active_profile_id: Some("p1".into()),
        profiles: vec![mdns_profile.clone(), proxy_profile.clone()],
        auto_failover: true,
        gateway_auth_token: Some("bearer-token-xyz".into()),
        ..CoreConfig::default()
    };
    let client_cfg = GatewayClientConfig {
        transport,
        auth_token: Some("bearer-token-xyz".into()),
        timeout: Duration::from_secs(5),
        max_response_bytes: 1024,
        allow_loopback_target: false,
    };

    assert!(!format!("{auth:?}").contains("socks-password-xyz"));
    assert!(!format!("{mdns_profile:?}").contains("enc-key-secret-xyz"));
    assert!(!format!("{mdns_profile:?}").contains("profile-token-xyz"));
    assert!(!format!("{proxy_profile:?}").contains("proxy-pass-xyz"));
    assert!(!format!("{proxy_profile:?}").contains("proxy-gw-tok-xyz"));
    assert!(!redact_proxy_url("http://u:pw-999@127.0.0.1:8080").contains("pw-999"));
    assert!(!format!("{cfg:?}").contains("bearer-token-xyz"));
    assert!(!format!("{cfg:?}").contains("enc-key-secret-xyz"));
    assert!(!format!("{cfg:?}").contains("socks-password-xyz"));
    assert!(!format!("{cfg:?}").contains("proxy-pass-xyz"));
    assert!(!format!("{client_cfg:?}").contains("bearer-token-xyz"));
    assert!(!format!("{client_cfg:?}").contains("socks-password-xyz"));
}

#[test]
fn config_saves_atomically_and_round_trips() {
    let dir = unique_temp_dir("config");
    let path = dir.join("config.json");
    let cfg = CoreConfig {
        active_profile_id: Some("p1".into()),
        profiles: vec![
            Profile {
                id: "p1".into(),
                name: "Local".into(),
                backend: ConnectionBackend::MasterDns {
                    domain: "t.example.org".into(),
                    resolvers: vec!["9.9.9.9:53".into()],
                    encryption_method: 1,
                    encryption_key: "enc-secret".into(),
                    transport: TunnelTransport::FixedTcp {
                        endpoint: "127.0.0.1:9000".parse().expect("addr"),
                    },
                    extra_args: vec!["--flag".into()],
                },
                gateway_auth_token: Some("tok-123".into()),
            },
            Profile {
                id: "p2".into(),
                name: "Direct".into(),
                backend: ConnectionBackend::Direct {
                    gateway_endpoint: "https://gw.example.org".into(),
                },
                gateway_auth_token: None,
            },
        ],
        auto_failover: true,
        gateway_auth_token: Some("tok-fallback".into()),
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

#[test]
fn migrates_legacy_v020_config_automatically() {
    let legacy_json = r#"{
        "selected_profile_id": "legacy-1",
        "profiles": [
            {
                "id": "legacy-1",
                "name": "Old Server",
                "domain": "t.old.example",
                "resolvers": ["1.1.1.1:53"],
                "encryption_method": 2,
                "encryption_key": "old-key",
                "transport": {
                    "type": "fixed_tcp",
                    "endpoint": "127.0.0.1:4040"
                },
                "extra_args": []
            }
        ],
        "gateway_auth_token": "old-tok",
        "timeout_secs": 20,
        "max_response_bytes": 131072
    }"#;

    let migrated = parse_config(legacy_json).expect("migrate legacy config");
    assert_eq!(migrated.active_profile_id.as_deref(), Some("legacy-1"));
    assert!(!migrated.auto_failover);
    assert_eq!(migrated.timeout_secs, 20);
    assert_eq!(migrated.max_response_bytes, 131_072);
    assert_eq!(migrated.gateway_auth_token.as_deref(), Some("old-tok"));
    assert_eq!(migrated.profiles.len(), 1);
    let p = &migrated.profiles[0];
    assert_eq!(p.id, "legacy-1");
    assert_eq!(p.name, "Old Server");
    assert_eq!(p.gateway_auth_token.as_deref(), Some("old-tok"));
    match &p.backend {
        ConnectionBackend::MasterDns {
            domain,
            encryption_method,
            encryption_key,
            transport,
            ..
        } => {
            assert_eq!(domain, "t.old.example");
            assert_eq!(*encryption_method, 2);
            assert_eq!(encryption_key, "old-key");
            assert_eq!(
                *transport,
                TunnelTransport::FixedTcp {
                    endpoint: "127.0.0.1:4040".parse().expect("addr")
                }
            );
        }
        other => panic!("expected MasterDns backend, got {other:?}"),
    }
}

#[test]
fn normalizes_gateway_and_validates_proxy_urls() {
    assert_eq!(
        normalize_gateway_url("127.0.0.1:4040").expect("bare"),
        "http://127.0.0.1:4040"
    );
    assert_eq!(
        normalize_gateway_url("https://gw.example.org/").expect("https"),
        "https://gw.example.org"
    );
    assert_eq!(
        normalize_gateway_url("https://gw.example.org/api/").expect("https path"),
        "https://gw.example.org/api"
    );
    assert!(normalize_gateway_url("   ").is_err());
    assert!(normalize_gateway_url("ftp://gw.example.org").is_err());
    assert!(normalize_gateway_url("https://user:pw@gw.example.org").is_err());
    assert!(normalize_gateway_url("https://gw.example.org?a=1").is_err());
    assert!(normalize_gateway_url("http://has space:4040").is_err());

    for valid_proxy in [
        "socks5h://127.0.0.1:1080",
        "socks5://user:pass@127.0.0.1:1080",
        "http://127.0.0.1:8080",
        "https://proxy.example.org:8443",
    ] {
        assert!(
            validate_proxy_url(valid_proxy).is_ok(),
            "expected valid proxy: {valid_proxy}"
        );
    }
    assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
    assert!(validate_proxy_url("127.0.0.1:1080").is_err());
}

#[test]
fn share_uri_round_trips_all_backends_and_rejects_invalid() {
    let profiles = vec![
        Profile {
            id: "orig-1".into(),
            name: "Tunnel Node".into(),
            backend: ConnectionBackend::MasterDns {
                domain: "t.example.org".into(),
                resolvers: vec!["1.1.1.1:53".into()],
                encryption_method: 1,
                encryption_key: "key-123".into(),
                transport: TunnelTransport::Socks5 {
                    proxy_addr: "127.0.0.1:1080".parse().expect("addr"),
                    auth: None,
                    gateway_endpoint: "203.0.113.10:4040".into(),
                },
                extra_args: vec![],
            },
            gateway_auth_token: Some("tok-mdns".into()),
        },
        Profile {
            id: "orig-2".into(),
            name: "SOCKS Node".into(),
            backend: ConnectionBackend::CustomProxy {
                proxy_url: "socks5h://alice:pw@127.0.0.1:1080".into(),
                gateway_endpoint: "https://gw.example.org".into(),
            },
            gateway_auth_token: Some("tok-proxy".into()),
        },
        Profile {
            id: "orig-3".into(),
            name: "Direct HTTPS".into(),
            backend: ConnectionBackend::Direct {
                gateway_endpoint: "https://direct.example.org".into(),
            },
            gateway_auth_token: None,
        },
    ];

    for p in &profiles {
        let uri = encode_profile_uri(p).expect("encode uri");
        assert!(uri.starts_with(SHARE_URI_PREFIX), "uri: {uri}");
        let decoded = decode_profile_uri(&uri).expect("decode uri");
        assert_eq!(decoded.name, p.name);
        assert_eq!(decoded.backend, p.backend);
        assert_eq!(decoded.gateway_auth_token, p.gateway_auth_token);
        assert!(!decoded.id.is_empty());
    }

    for bad in [
        "https://example.org/not-mewser",
        "mewser://v1/",
        "mewser://v1/!!!not-base64!!!",
        "mewser://v1/e30", // {} missing required fields
    ] {
        assert!(decode_profile_uri(bad).is_err(), "expected err for {bad}");
    }
}

#[test]
fn master_dns_tag_serializes_canonical_and_accepts_legacy_alias() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    let profile = Profile {
        id: "m1".into(),
        name: "Tunnel".into(),
        backend: ConnectionBackend::MasterDns {
            domain: "t.example.org".into(),
            resolvers: vec!["1.1.1.1:53".into()],
            encryption_method: 1,
            encryption_key: "secret".into(),
            transport: TunnelTransport::FixedTcp {
                endpoint: "127.0.0.1:4040".parse().expect("addr"),
            },
            extra_args: vec![],
        },
        gateway_auth_token: None,
    };

    assert_eq!(profile.backend_kind(), "master_dns");
    let json = serde_json::to_value(&profile.backend).expect("serialize backend");
    assert_eq!(json["type"], "master_dns");

    // Config deserialization accepts both canonical "master_dns" and alias "masterdns"
    for tag in ["master_dns", "masterdns"] {
        let cfg_json = format!(
            r#"{{
                "active_profile_id": "m1",
                "profiles": [{{
                    "id": "m1",
                    "name": "Tunnel",
                    "backend": {{
                        "type": "{tag}",
                        "domain": "t.example.org",
                        "resolvers": ["1.1.1.1:53"],
                        "encryption_method": 1,
                        "encryption_key": "secret",
                        "transport": {{ "type": "fixed_tcp", "endpoint": "127.0.0.1:4040" }}
                    }}
                }}]
            }}"#
        );
        let parsed = parse_config(&cfg_json).expect("parse config with tag");
        assert!(matches!(
            parsed.profiles[0].backend,
            ConnectionBackend::MasterDns { .. }
        ));

        let payload_json = format!(
            r#"{{"name":"Tunnel","backend":{{"type":"{tag}","domain":"t.example.org","resolvers":["1.1.1.1:53"],"encryption_method":1,"encryption_key":"secret","transport":{{"type":"fixed_tcp","endpoint":"127.0.0.1:4040"}}}}}}"#
        );
        let uri = format!(
            "{SHARE_URI_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(payload_json.as_bytes())
        );
        let decoded = decode_profile_uri(&uri).expect("decode uri with tag");
        assert!(matches!(
            decoded.backend,
            ConnectionBackend::MasterDns { .. }
        ));
    }
}
