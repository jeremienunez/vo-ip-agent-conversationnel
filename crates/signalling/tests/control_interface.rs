//! What the other services can ask, over gRPC.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use tonic::Code;

use voip_common::proto::common::{CallId, EventType, SipUri};
use voip_common::proto::sip as pb;
use voip_common::proto::sip::invite_event::Event;
use voip_testkit::{assert_they_talk, Platform, DOMAIN};

fn invite(from: &str, to: &str, domain: &str) -> pb::InviteRequest {
    let uri = |user: &str, domain: &str| {
        Some(SipUri {
            user: user.into(),
            domain: domain.into(),
            ..Default::default()
        })
    };
    pb::InviteRequest {
        from: uri(from, ""),
        to: uri(to, domain),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_can_be_started_and_ended() {
    let platform = Platform::start().await;
    let mut alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut grpc = platform.grpc().await;
    let ends_of_bob = pb::EventFilter {
        event_types: vec![EventType::CallEnded.into()],
        user_filters: vec!["bob".into()],
        ..Default::default()
    };
    let subscription = pb::SubscribeRequest {
        filters: vec![ends_of_bob],
    };
    let mut events = grpc.subscribe(subscription).await.unwrap().into_inner();

    let progress = grpc.invite(invite("alice", "bob", "")).await;
    let mut progress = progress.unwrap().into_inner();
    let first = progress.message().await.unwrap().unwrap();
    let id = first.call_id.unwrap().id;

    // Alice's phone rings first; bob's only once she answered.
    let alice_call = alice.answer().await;
    let bob_call = bob.answer().await;
    let mut seen = Vec::new();
    while let Some(event) = progress.message().await.unwrap() {
        seen.push(event.event.unwrap());
    }
    assert!(matches!(seen.last(), Some(Event::Answer(_))), "{seen:?}");
    assert_they_talk(&alice_call, &bob_call).await;

    let call_id = Some(CallId {
        id: id.clone(),
        ..Default::default()
    });
    let bye = pb::ByeRequest {
        call_id: call_id.clone(),
        reason: "test over".into(),
    };
    grpc.bye(bye).await.unwrap();
    tokio::join!(alice_call.ended(), bob_call.ended());

    let ended = events.message().await.unwrap().unwrap().event.unwrap();
    assert_eq!(ended.correlation_id, id);
    assert_eq!(ended.metadata["reason"], "test over");
    let gone = grpc.get_call(pb::GetCallRequest { call_id }).await;
    assert_eq!(gone.unwrap_err().code(), Code::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_that_cannot_be_placed_are_refused() {
    let platform = Platform::start().await;
    let _alice = platform.registered("alice").await;
    let mut grpc = platform.grpc().await;
    for (from, to, domain, code) in [
        ("alice", "bob", "", Code::FailedPrecondition),
        ("alice", "nobody", DOMAIN, Code::NotFound),
        ("alice", "bob", "elsewhere.test", Code::NotFound),
        ("alice", "bob\r\nVia: x", "", Code::InvalidArgument),
        ("", "bob", "", Code::InvalidArgument),
    ] {
        let refused = grpc.invite(invite(from, to, domain)).await;
        let refused = refused.expect_err("must be refused");
        assert_eq!(refused.code(), code, "{from} calls {to}: {refused}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn registrations_are_listed_and_removed() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let _bob = platform.registered("bob").await;
    let mut grpc = platform.grpc().await;

    let everyone = pb::ListRegistrationsRequest::default();
    let list = grpc.list_registrations(everyone).await.unwrap();
    let registrations = list.into_inner().registrations;
    let users: Vec<_> = registrations
        .iter()
        .map(|registration| registration.uri.as_ref().unwrap().user.as_str())
        .collect();
    assert_eq!(users, ["alice", "bob"]);

    let registration_id = registrations[1].id.clone();
    let unregister = pb::UnregisterRequest { registration_id };
    grpc.unregister(unregister).await.unwrap();
    assert_eq!(alice.refused("bob").await, 480);

    let stats = grpc.get_stats(pb::GetStatsRequest {}).await.unwrap();
    assert_eq!(stats.into_inner().registrations, 1);
}
