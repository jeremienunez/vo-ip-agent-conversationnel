//! Passwords cannot be tried for ever.

#[path = "support/raw.rs"]
mod raw;
mod support;

use raw::{authorization, RawPhone};
use support::Platform;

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
    let guesser = RawPhone::new(&platform, "alice").await;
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
    let bob = RawPhone::new(&platform, "bob").await;
    let accepted = attempt(&bob, "bob", "bob-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_can_try_again_after_the_block() {
    let platform =
        Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "1"), ("SIP_AUTH_BLOCK_SECS", "1")]).await;
    let phone = RawPhone::new(&platform, "alice").await;
    attempt(&phone, "alice", "typo").await;
    let blocked = attempt(&phone, "alice", "alice-pw").await;
    assert!(blocked.starts_with("SIP/2.0 503"), "{blocked}");

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let accepted = attempt(&phone, "alice", "alice-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}
