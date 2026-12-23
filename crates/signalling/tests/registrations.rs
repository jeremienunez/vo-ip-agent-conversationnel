//! Who may register, and call.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_testkit::{PhoneSettings, Platform, Protocol};

#[tokio::test(flavor = "multi_thread")]
async fn wrong_credentials_are_refused() {
    let platform = Platform::start().await;
    let guesser = PhoneSettings::of("alice").password("guess");
    let guesser = platform.phone(guesser).await;
    assert_eq!(guesser.register().await, 401);
    let unknown = platform.phone(PhoneSettings::of("mallory")).await;
    assert_eq!(unknown.register().await, 401);

    // Registering is not enough to call: the INVITE is authenticated too.
    let _bob = platform.registered("bob").await;
    assert_eq!(guesser.refused("bob").await, 401);
    assert!(!platform.metrics.export().contains("voip_calls_total{"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_cannot_act_as_another() {
    let platform = Platform::start().await;
    let _bob = platform.registered("bob").await;
    // Carol knows her own password and claims to be alice.
    let carol = PhoneSettings::of("alice")
        .login("carol")
        .password("carol-pw");
    let carol = platform.phone(carol).await;
    assert_eq!(carol.register().await, 403);
    assert_eq!(carol.refused("bob").await, 403);
    platform
        .wait_for_metric("voip_registration_total{result=\"forbidden\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_can_leave() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    for protocol in [Protocol::Udp, Protocol::Tcp, Protocol::Tls] {
        let bob = PhoneSettings::of("bob").protocol(protocol);
        let bob = platform.registered_with(bob).await;
        assert_eq!(bob.unregister().await, 200);
        assert_eq!(alice.refused("bob").await, 480, "{protocol:?}");
    }
    platform
        .wait_for_metric("voip_registration_total{result=\"unregistered\"} 3")
        .await;
}
