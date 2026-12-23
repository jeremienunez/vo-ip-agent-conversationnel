//! Attacks on the accounts: guessing passwords, replaying a registration.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_testkit::raw::{authorization, parameter, RawPhone};
use voip_testkit::Platform;

/// Register once with `password` and return the answer.
async fn attempt(phone: &RawPhone, user: &str, password: &str) -> String {
    let challenge = phone.register(None).await;
    assert!(challenge.starts_with("SIP/2.0 401"), "{challenge}");
    let credentials = authorization(user, password, &challenge, "00000001");
    phone.register(Some(&credentials)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_passwords_block_the_account_for_their_source() {
    let platform = Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "3")]).await;
    let guesser = RawPhone::new(platform.sip_addr, "alice").await;
    for guess in ["alice", "1234", "password"] {
        let refused = attempt(&guesser, "alice", guess).await;
        assert!(refused.starts_with("SIP/2.0 401"), "{refused}");
    }

    // Even the right password is not looked at any more.
    let blocked = attempt(&guesser, "alice", "alice-pw").await;
    assert!(blocked.starts_with("SIP/2.0 503"), "{blocked}");
    let wait: u32 = blocked
        .lines()
        .find_map(|line| line.strip_prefix("Retry-After:"))
        .expect("the phone is not told when to come back")
        .trim()
        .parse()
        .unwrap();
    assert!((1..=300).contains(&wait), "{wait}");
    platform
        .wait_for_metric("voip_registration_total{result=\"blocked\"} 1")
        .await;

    // The other phones behind the same address still register.
    let bob = RawPhone::new(platform.sip_addr, "bob").await;
    let accepted = attempt(&bob, "bob", "bob-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_can_try_again_after_the_block() {
    let platform =
        Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "1"), ("SIP_AUTH_BLOCK_SECS", "1")]).await;
    let phone = RawPhone::new(platform.sip_addr, "alice").await;
    attempt(&phone, "alice", "typo").await;
    let blocked = attempt(&phone, "alice", "alice-pw").await;
    assert!(blocked.starts_with("SIP/2.0 503"), "{blocked}");

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let accepted = attempt(&phone, "alice", "alice-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

/// A REGISTER captured on the network must not let anyone else register: they
/// would receive the calls of the subscriber.
#[tokio::test(flavor = "multi_thread")]
async fn a_captured_registration_cannot_be_replayed() {
    let platform = Platform::start().await;
    let alice = RawPhone::new(platform.sip_addr, "alice").await;
    let thief = RawPhone::new(platform.sip_addr, "alice").await;

    let challenge = alice.register(None).await;
    assert!(challenge.starts_with("SIP/2.0 401"), "{challenge}");
    let captured = authorization("alice", "alice-pw", &challenge, "00000001");
    let accepted = alice.register(Some(&captured)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    let replayed = thief.register(Some(&captured)).await;
    assert!(replayed.starts_with("SIP/2.0 401"), "{replayed}");

    // Alice can still refresh her registration with the same challenge.
    let refreshed = authorization("alice", "alice-pw", &challenge, "00000002");
    let accepted = alice.register(Some(&refreshed)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    // A nonce that this server never issued.
    let forged = challenge.replace(parameter(&challenge, "nonce"), &"0f".repeat(16));
    let forged = thief
        .register(Some(&authorization(
            "alice", "alice-pw", &forged, "00000001",
        )))
        .await;
    assert!(forged.starts_with("SIP/2.0 401"), "{forged}");
}
