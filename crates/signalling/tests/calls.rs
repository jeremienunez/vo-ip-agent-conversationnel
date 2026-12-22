//! End-to-end calls between real SIP user agents, over UDP and RTP.

mod support;

use std::time::Duration;

use rvoip_sip::{EndpointEvent, EndpointEvents};
use support::{energy_at, exchange_tone, Platform, DOMAIN, WAIT};

use voip_common::proto::common::{CallId, EventType, SipUri};
use voip_common::proto::sip as pb;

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

    let mut grpc = platform.grpc().await;
    let calls = grpc
        .list_calls(pb::ListCallsRequest::default())
        .await
        .unwrap()
        .into_inner()
        .calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].state(), pb::CallState::StateAnswered);
    assert_eq!(calls[0].from.as_ref().unwrap().user, "alice");
    assert_eq!(calls[0].to.as_ref().unwrap().user, "bob");
    assert_eq!(calls[0].codecs[0].name, "PCMU");
    let quality = calls[0].qos.as_ref().unwrap();
    assert!(
        quality.packets_received > 0 && quality.packet_loss_percent < 5.0,
        "{quality:?}"
    );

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
    let mut grpc = platform.grpc().await;
    let mut state = async || {
        let list = grpc
            .list_calls(pb::ListCallsRequest::default())
            .await
            .unwrap();
        list.into_inner().calls[0].state()
    };

    let ((), result) = tokio::join!(
        wait_for_event(&bob, |e| matches!(e, EndpointEvent::RemoteHold { .. })),
        alice_call.hold()
    );
    result.unwrap();
    assert_eq!(state().await, pb::CallState::StateHeld);

    let ((), result) = tokio::join!(
        wait_for_event(&bob, |e| matches!(e, EndpointEvent::RemoteResume { .. })),
        alice_call.resume()
    );
    result.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(state().await, pb::CallState::StateAnswered);
    assert_two_way_audio(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_can_be_started_and_ended_from_the_control_interface() {
    let platform = Platform::start().await;
    let mut alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut grpc = platform.grpc().await;
    let mut all_events = grpc
        .subscribe(pb::SubscribeRequest {
            filters: vec![pb::EventFilter {
                event_types: vec![EventType::CallEnded.into()],
                user_filters: vec!["bob".into()],
                ..Default::default()
            }],
        })
        .await
        .unwrap()
        .into_inner();

    let uri = |user: &str| {
        Some(SipUri {
            user: user.into(),
            ..Default::default()
        })
    };
    let mut events = grpc
        .invite(pb::InviteRequest {
            from: uri("alice"),
            to: uri("bob"),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let first = events.message().await.unwrap().unwrap();
    let id = first.call_id.unwrap().id;

    // Alice's phone rings first; bob's only once she answered.
    let alice_call = alice.answer().await;
    let bob_call = bob.answer().await;
    let mut seen = Vec::new();
    while let Some(event) = events.message().await.unwrap() {
        seen.push(event.event.unwrap());
    }
    assert!(
        matches!(seen.last(), Some(pb::invite_event::Event::Answer(_))),
        "{seen:?}"
    );
    assert_two_way_audio(&alice_call, &bob_call).await;

    let call_id = Some(CallId {
        id: id.clone(),
        ..Default::default()
    });
    grpc.bye(pb::ByeRequest {
        call_id: call_id.clone(),
        reason: "test over".into(),
    })
    .await
    .unwrap();
    alice_call.wait_for_end(WAIT).await.unwrap();
    bob_call.wait_for_end(WAIT).await.unwrap();

    let ended = all_events.message().await.unwrap().unwrap().event.unwrap();
    assert_eq!(ended.correlation_id, id);
    assert_eq!(ended.metadata["reason"], "test over");
    let gone = grpc
        .get_call(pb::GetCallRequest { call_id })
        .await
        .unwrap_err();
    assert_eq!(gone.code(), tonic::Code::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_interface_refuses_calls_it_cannot_place() {
    let platform = Platform::start().await;
    let _alice = platform.registered("alice").await;
    let mut grpc = platform.grpc().await;
    let mut invite = async |from: &str, to: &str, domain: &str| {
        let uri = |user: &str, domain: &str| {
            Some(SipUri {
                user: user.into(),
                domain: domain.into(),
                ..Default::default()
            })
        };
        grpc.invite(pb::InviteRequest {
            from: uri(from, ""),
            to: uri(to, domain),
            ..Default::default()
        })
        .await
        .expect_err("must be refused")
        .code()
    };
    assert_eq!(
        invite("alice", "bob", "").await,
        tonic::Code::FailedPrecondition
    );
    assert_eq!(
        invite("alice", "nobody", DOMAIN).await,
        tonic::Code::NotFound
    );
    assert_eq!(
        invite("alice", "bob", "elsewhere.test").await,
        tonic::Code::NotFound
    );
    assert_eq!(
        invite("alice", "bob\r\nVia: x", "").await,
        tonic::Code::InvalidArgument
    );
    assert_eq!(invite("", "bob", "").await, tonic::Code::InvalidArgument);
}

#[tokio::test(flavor = "multi_thread")]
async fn phones_can_unregister_or_be_unregistered() {
    let platform = Platform::start().await;
    let mut alice = platform.registered("alice").await;
    let _bob = platform.registered("bob").await;
    let mut grpc = platform.grpc().await;

    let list = grpc
        .list_registrations(pb::ListRegistrationsRequest::default())
        .await
        .unwrap()
        .into_inner();
    let users: Vec<_> = list
        .registrations
        .iter()
        .map(|r| r.uri.as_ref().unwrap().user.as_str())
        .collect();
    assert_eq!(users, ["alice", "bob"]);

    grpc.unregister(pb::UnregisterRequest {
        registration_id: list.registrations[1].id.clone(),
    })
    .await
    .unwrap();
    assert_eq!(alice.refused("bob").await, 480);

    alice.endpoint.unregister().await.unwrap();
    platform
        .wait_for_metric("voip_registration_total{result=\"unregistered\"} 1")
        .await;
    let stats = grpc
        .get_stats(pb::GetStatsRequest {})
        .await
        .unwrap()
        .into_inner();
    assert_eq!(stats.registrations, 0);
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
