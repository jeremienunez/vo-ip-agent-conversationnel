//! End-to-end calls between real SIP user agents, over UDP and RTP.

mod support;

use std::time::Duration;

use rvoip_sip::{EndpointEvent, EndpointEvents};
use support::{energy_at, exchange_tone, Platform, WAIT};

const ALICE_TONE: f32 = 400.0;
const BOB_TONE: f32 = 1000.0;

async fn assert_two_way_audio(alice: &rvoip_sip::EndpointCall, bob: &rvoip_sip::EndpointCall) {
    let duration = Duration::from_millis(1500);
    let (heard_by_alice, heard_by_bob) = tokio::join!(
        exchange_tone(alice, ALICE_TONE, duration),
        exchange_tone(bob, BOB_TONE, duration),
    );
    for (name, samples, expected, own) in [
        ("alice", heard_by_alice, BOB_TONE, ALICE_TONE),
        ("bob", heard_by_bob, ALICE_TONE, BOB_TONE),
    ] {
        assert!(
            samples.len() >= 8000,
            "{name} only heard {} samples",
            samples.len()
        );
        assert!(
            energy_at(&samples, expected) > 0.8,
            "{name} does not hear the other party"
        );
        assert!(energy_at(&samples, own) < 0.05, "{name} hears themselves");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_registered_phones_talk_to_each_other() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());
    let alice_call = alice_call.unwrap();
    assert_two_way_audio(&alice_call, &bob_call).await;

    platform.wait_for_metric("voip_calls_active_total 1").await;
    platform
        .wait_for_metric("voip_media_sessions_active 1")
        .await;
    // The quality is measured every two seconds, and a phone that hangs up
    // takes its statistics away.
    tokio::time::sleep(Duration::from_millis(2500)).await;

    alice_call.hangup_and_wait(WAIT).await.unwrap();
    bob_call.wait_for_end(WAIT).await.unwrap();
    platform
        .wait_for_metric("voip_calls_total{outcome=\"completed\"} 1")
        .await;
    platform.wait_for_metric("voip_calls_active_total 0").await;
    platform
        .wait_for_metric("voip_media_sessions_active 0")
        .await;
    // One measurement per direction.
    platform
        .wait_for_metric("voip_rtp_packet_loss_ratio_count 2")
        .await;
    platform.service.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_callee_can_hang_up_too() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());

    bob_call.hangup_and_wait(WAIT).await.unwrap();
    alice_call.unwrap().wait_for_end(WAIT).await.unwrap();
    platform
        .wait_for_metric("voip_calls_total{outcome=\"completed\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn phones_with_different_codecs_are_transcoded() {
    let platform = Platform::start().await;
    let alice = platform
        .registered_with("alice", |c| c.offered_codecs = vec![8, 101])
        .await;
    let mut bob = platform
        .registered_with("bob", |c| c.offered_codecs = vec![0, 101])
        .await;

    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());
    let alice_call = alice_call.unwrap();
    assert_eq!(
        alice_call.negotiated_media().await.unwrap().unwrap().codec,
        "PCMA"
    );
    assert_two_way_audio(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_credentials_are_refused() {
    let platform = Platform::start().await;
    let mut wrong_password = platform.phone("alice", "guess").await;
    assert!(!wrong_password.register().await);
    let mut unknown = platform.phone("mallory", "alice-pw").await;
    assert!(!unknown.register().await);

    // Registering is not enough to call: the INVITE is authenticated too.
    let _bob = platform.registered("bob").await;
    assert!(wrong_password.call("bob").await.is_err());
    assert!(
        platform
            .metrics
            .export()
            .contains("voip_registrations_active 0")
            || platform
                .metrics
                .export()
                .contains("voip_registrations_active 1")
    );
    assert!(!platform.metrics.export().contains("voip_calls_total{"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_cannot_act_as_another() {
    let platform = Platform::start().await;
    let _bob = platform.registered("bob").await;
    // Carol knows her own password and claims to be alice.
    let mut carol = platform
        .phone_as("alice", "carol", "carol-pw", |_| {})
        .await;
    assert!(!carol.register().await);
    assert_eq!(carol.refused("bob").await, 403);
    platform
        .wait_for_metric("voip_registration_total{result=\"forbidden\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_that_cannot_be_connected_are_refused_with_the_right_status() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    assert_eq!(alice.refused("nobody").await, 404);
    assert_eq!(alice.refused("carol").await, 480);

    let (status, ()) = tokio::join!(alice.refused("bob"), async {
        bob.endpoint
            .wait_for_incoming()
            .await
            .unwrap()
            .busy()
            .await
            .unwrap();
    });
    assert_eq!(status, 486);
    platform
        .wait_for_metric("voip_calls_total{outcome=\"busy\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_by_itself() {
    let platform = Platform::start_with(&[("SIP_RING_TIMEOUT_SECS", "1")]).await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    let mut events = bob.endpoint.events().await.unwrap();
    let (status, incoming) = tokio::join!(alice.refused("bob"), bob.endpoint.wait_for_incoming());
    assert_eq!(status, 480);
    let cancelled = |e: &EndpointEvent| matches!(e, EndpointEvent::CallCancelled { .. });
    wait_in(&mut events, cancelled).await;
    drop(incoming);
    platform
        .wait_for_metric("voip_calls_total{outcome=\"no_answer\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_who_gives_up_stops_the_ringing() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    let call = alice.dial("bob").await;
    let incoming = bob.endpoint.wait_for_incoming().await.unwrap();
    let (cancelled, ()) = tokio::join!(
        wait_for_event(&bob, |e| matches!(e, EndpointEvent::CallCancelled { .. })),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            call.hangup().await.unwrap();
        }
    );
    let () = cancelled;
    drop(incoming);
    platform
        .wait_for_metric("voip_calls_total{outcome=\"cancelled\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_phone_of_the_callee_rings_and_the_first_answer_wins() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut desk = platform.registered("bob").await;
    let mut mobile = platform.registered("bob").await;

    let mobile_cancelled = async {
        let incoming = mobile.endpoint.wait_for_incoming().await.unwrap();
        wait_for_event(&mobile, |e| {
            matches!(e, EndpointEvent::CallCancelled { .. })
        })
        .await;
        drop(incoming);
    };
    let desk_answers = async {
        let incoming = desk.endpoint.wait_for_incoming().await.unwrap();
        // Leave the other phone the time to ring.
        tokio::time::sleep(Duration::from_millis(500)).await;
        incoming.answer().await.unwrap()
    };
    let (alice_call, desk_call, ()) =
        tokio::join!(alice.call("bob"), desk_answers, mobile_cancelled);
    assert_two_way_audio(&alice_call.unwrap(), &desk_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hold_and_resume_reach_the_other_party() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());
    let alice_call = alice_call.unwrap();

    let ((), result) = tokio::join!(
        wait_for_event(&bob, |e| matches!(e, EndpointEvent::RemoteHold { .. })),
        alice_call.hold()
    );
    result.unwrap();

    let ((), result) = tokio::join!(
        wait_for_event(&bob, |e| matches!(e, EndpointEvent::RemoteResume { .. })),
        alice_call.resume()
    );
    result.unwrap();
    assert_two_way_audio(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_service_hangs_up_the_calls() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = tokio::join!(alice.call("bob"), bob.answer());
    let alice_call = alice_call.unwrap();

    let (_, alice_end, bob_end) = tokio::join!(
        platform.service.shut_down(),
        alice_call.wait_for_end(WAIT),
        bob_call.wait_for_end(WAIT)
    );
    alice_end.unwrap();
    bob_end.unwrap();
}

async fn wait_for_event(phone: &support::Phone, matches: impl Fn(&EndpointEvent) -> bool) {
    let mut events = phone.endpoint.events().await.unwrap();
    wait_in(&mut events, matches).await;
}

/// Same as [`wait_for_event`], for an event that may already have happened
/// since the subscription.
async fn wait_in(events: &mut EndpointEvents, matches: impl Fn(&EndpointEvent) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = events.next().await.unwrap() {
            if matches(&event) {
                return;
            }
        }
        panic!("the phone stopped");
    })
    .await
    .expect("the phone did not receive the expected event");
}
