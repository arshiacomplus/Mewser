use std::path::PathBuf;
use std::time::Duration;

use mewser_core::{CoreError, MasterDnsController, MasterDnsLaunchSpec, TunnelState};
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
