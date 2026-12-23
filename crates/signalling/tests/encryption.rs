//! Calls over TLS and encrypted audio (SRTP).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_testkit::{assert_they_talk, PhoneSettings, Platform, Protocol};

fn over(protocol: Protocol, user: &str) -> PhoneSettings {
    PhoneSettings::of(user).protocol(protocol)
}

#[tokio::test(flavor = "multi_thread")]
async fn phones_on_tls_have_everything_encrypted() {
    let platform = Platform::start().await;
    let alice = over(Protocol::Tls, "alice").encrypted();
    let alice = platform.registered_with(alice).await;
    // Bob's phone does not ask for encryption, but accepts it.
    let bob = over(Protocol::Tls, "bob");
    let mut bob = platform.registered_with(bob).await;

    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert!(alice_call.is_encrypted() && bob_call.is_encrypted());
    assert_they_talk(&alice_call, &bob_call).await;
    tokio::join!(alice_call.hold(), bob_call.held());
    tokio::join!(alice_call.resume(), bob_call.resumed());
    assert_they_talk(&alice_call, &bob_call).await;
    bob_call.hang_up().await;
    alice_call.ended().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_encrypts_talks_to_one_that_does_not() {
    let platform = Platform::start().await;
    let alice = over(Protocol::Tls, "alice").encrypted();
    let alice = platform.registered_with(alice).await;
    let mut bob = platform.registered_with(over(Protocol::Tcp, "bob")).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert!(alice_call.is_encrypted());
    assert!(!bob_call.is_encrypted());
    assert_they_talk(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn encryption_can_be_required() {
    let platform = Platform::start_with(&[("MEDIA_ENCRYPTION", "required")]).await;
    let clear = platform.registered("alice").await;
    let _bob = platform.registered("bob").await;
    assert_eq!(clear.refused("bob").await, 488);
}
