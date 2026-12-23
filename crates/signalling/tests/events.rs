//! What the rest of the platform hears on NATS.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;

use prost::Message;
use tokio_stream::StreamExt;

use voip_common::proto::common::Event;
use voip_common::EventBus;
use voip_testkit::{soon, Platform};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_NATS_URL"]
async fn calls_and_registrations_are_published() {
    let url = std::env::var("TEST_NATS_URL").expect("TEST_NATS_URL is not set");
    // Others may use the same server: nobody else has this name.
    let bob = format!("bob-{}", uuid::Uuid::new_v4().simple());
    let accounts = format!("alice:alice-pw,{bob}:{bob}-pw");
    let bus = EventBus::connect(&url).await.unwrap();
    let mut messages = bus.subscribe("voip.>").await.unwrap();
    bus.flush().await.unwrap();

    let platform = Platform::start_with(&[("NATS_URL", &url), ("SIP_ACCOUNTS", &accounts)]).await;
    let alice = platform.registered("alice").await;
    let mut phone_of_bob = platform.registered(&bob).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut phone_of_bob).await;
    alice_call.hang_up().await;
    bob_call.ended().await;
    // Nothing may be lost when the service stops just after.
    platform.service.shut_down().await;

    let mut subjects = Vec::new();
    let mut last = HashMap::new();
    while subjects.last().map(String::as_str) != Some("voip.call.ended") {
        let message = soon("event", messages.next()).await.unwrap();
        let event = Event::decode(message.payload).unwrap();
        let about_bob = |value: &String| value.contains(&bob);
        if event.metadata.values().any(about_bob) {
            subjects.push(message.subject.to_string());
            last = event.metadata;
        }
    }
    let expected = [
        "voip.registration.success",
        // Received, then ringing.
        "voip.call.started",
        "voip.call.started",
        "voip.call.answered",
        "voip.call.ended",
    ];
    assert_eq!(subjects, expected);
    assert!(last["callee"].contains(&bob), "{last:?}");
    assert!(last["duration_ms"].parse::<u64>().is_ok(), "{last:?}");
}
