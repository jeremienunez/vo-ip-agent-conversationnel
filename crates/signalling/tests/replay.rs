//! A REGISTER captured on the network must not let anyone else register: they
//! would receive the calls of the subscriber.

#[path = "support/raw.rs"]
mod raw;
mod support;

use raw::{authorization, parameter, RawPhone};
use support::Platform;

#[tokio::test(flavor = "multi_thread")]
async fn a_captured_registration_cannot_be_replayed() {
    let platform = Platform::start().await;
    let alice = RawPhone::new(&platform, "alice").await;
    let thief = RawPhone::new(&platform, "alice").await;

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
