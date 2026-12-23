//! The program itself: settings, probes, orderly stop.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_testkit::raw::{authorization, RawPhone};
use voip_testkit::{free_address, isolated, Program, DOMAIN};

const PROGRAM: &str = env!("CARGO_BIN_EXE_voip-signalling");

#[tokio::test(flavor = "multi_thread")]
async fn it_serves_phones_until_it_is_asked_to_stop() {
    let (sip, admin) = (free_address().await, free_address().await);
    let variables = [
        ("SIP_BIND_ADDR", &*sip.to_string()),
        ("SIP_DOMAIN", DOMAIN),
        ("SIP_ACCOUNTS", "alice:alice-pw"),
        ("GRPC_BIND_ADDR", "127.0.0.1:0"),
        ("ADMIN_BIND_ADDR", &*admin.to_string()),
        ("LOG_LEVEL", "warn"),
    ];
    let program = Program::start(PROGRAM, &variables, admin).await;

    let alice = RawPhone::new(sip, "alice").await;
    let challenge = alice.register(None).await;
    let proof = authorization("alice", "alice-pw", &challenge, "00000001");
    let welcome = alice.register(Some(&proof)).await;
    assert!(welcome.starts_with("SIP/2.0 200"), "{welcome}");

    let health = program.get("/health").await;
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let metrics = program.get("/metrics").await;
    assert!(
        metrics.contains("voip_registration_total{result=\"success\"} 1"),
        "{metrics}"
    );
    // Four sockets per call: the usual limit is raised.
    #[cfg(target_os = "linux")]
    assert!(!metrics.contains("voip_process_max_fds 1024"), "{metrics}");
    assert!(program.stop().await.success());
}

#[tokio::test]
async fn a_mistake_in_the_settings_is_named() {
    let output = isolated(PROGRAM)
        .env("SIP_BIND_ADDR", "not-an-address")
        .output()
        .await
        .unwrap();
    assert!(!output.status.success());
    let explanation = String::from_utf8_lossy(&output.stderr);
    assert!(explanation.contains("SIP_BIND_ADDR"), "{explanation}");
}
