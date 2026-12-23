//! The program itself: settings, probes, logs, orderly stop.

use voip_common::digest::ha1;
use voip_testkit::raw::{authorization, RawPhone};
use voip_testkit::{
    assert_they_talk, free_address, isolated, Certificate, Peer, Phone, PhoneSettings, Program,
    Protocol, DOMAIN,
};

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
    let mut program = Program::start(PROGRAM, &variables, admin).await;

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

/// Logs are copied, kept and read by many: even the most detailed ones must not
/// help anyone to register or to listen to a call.
#[tokio::test(flavor = "multi_thread")]
async fn the_logs_contain_no_secret() {
    const TOKEN: &str = "service-secret-0123456789-0123456789";
    let certificate = Certificate::self_signed();
    let [pem, key] = [certificate.path(), certificate.key()];
    let (sip, tls, admin) = (
        free_address().await,
        free_address().await,
        free_address().await,
    );
    let variables = [
        ("SIP_BIND_ADDR", &*sip.to_string()),
        ("SIP_TLS_BIND_ADDR", &*tls.to_string()),
        ("SIP_TLS_CERT_PATH", pem.to_str().unwrap()),
        ("SIP_TLS_KEY_PATH", key.to_str().unwrap()),
        ("SIP_DOMAIN", DOMAIN),
        ("SIP_ACCOUNTS", "alice:alice-pw,bob:bob-pw"),
        ("GRPC_BIND_ADDR", "127.0.0.1:0"),
        ("ADMIN_BIND_ADDR", &*admin.to_string()),
        ("INTERNAL_GRPC_TOKEN", TOKEN),
        ("LOG_LEVEL", "trace"),
    ];
    let program = Program::start_with_logs(PROGRAM, &variables, admin).await;

    let phone = async |settings: PhoneSettings, protocol, address| {
        let server = Peer { protocol, address };
        Phone::start(settings.protocol(protocol), server, &pem).await
    };
    let alice = PhoneSettings::of("alice").encrypted();
    let alice = phone(alice, Protocol::Tls, tls).await;
    let mut bob = phone(PhoneSettings::of("bob"), Protocol::Udp, sip).await;
    assert_eq!((alice.register().await, bob.register().await), (200, 200));
    let typo = PhoneSettings::of("bob").password("mistyped-pw");
    assert_eq!(phone(typo, Protocol::Udp, sip).await.register().await, 401);
    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());
    let alice_call = alice_call.unwrap();
    assert!(alice_call.is_encrypted());
    assert_they_talk(&alice_call, &bob_call).await;
    alice_call.hang_up().await;
    bob_call.ended().await;

    let said = program.stop_and_read_logs().await;
    assert!(said.contains("call finished"), "these are not the logs");
    for secret in [
        "alice-pw",
        "bob-pw",
        "mistyped-pw",
        &ha1("alice", DOMAIN, "alice-pw"),
        &ha1("bob", DOMAIN, "bob-pw"),
        TOKEN,
        // The keys of the audio, and the proofs from which weak passwords can
        // be guessed.
        "inline:",
        "response=",
    ] {
        let line = said.lines().find(|line| line.contains(secret));
        assert!(line.is_none(), "{secret}: {line:?}");
    }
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
