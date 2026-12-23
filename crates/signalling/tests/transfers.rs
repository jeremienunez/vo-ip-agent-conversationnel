//! Giving one's place in a call to someone else.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_common::proto::common::{CallId, SipUri};
use voip_common::proto::sip as pb;
use voip_testkit::{assert_they_talk, Platform};

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_transfers_its_call_to_someone_else() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;

    bob_call.transfer_to("carol").await;
    let carol_call = carol.answer().await;
    assert_eq!(bob_call.transferred().await, 200);
    bob_call.ended().await;
    assert_they_talk(&alice_call, &carol_call).await;

    let mut grpc = platform.grpc().await;
    let calls = grpc.list_calls(pb::ListCallsRequest::default()).await;
    let calls = calls.unwrap().into_inner().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].transferred_to.as_ref().unwrap().user, "carol");
    assert_eq!(calls[0].transferred_by.as_ref().unwrap().user, "bob");

    carol_call.hang_up().await;
    alice_call.ended().await;
    platform
        .wait_for_metric("voip_calls_total{outcome=\"completed\"} 1")
        .await;
    platform
        .wait_for_metric("voip_media_sessions_active 0")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_that_fails_changes_nothing() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;

    alice_call.transfer_to("carol").await;
    let (status, ()) = tokio::join!(alice_call.transferred(), carol.refuse(486));
    assert_eq!(status, 486);
    assert_they_talk(&alice_call, &bob_call).await;
}

/// Bob asks Carol before he passes Alice on to her.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_connects_its_two_calls_together() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    let (alice_call, bob_with_alice) = platform.conversation(&alice, &mut bob).await;
    tokio::join!(bob_with_alice.hold(), alice_call.held());
    let (bob_with_carol, carol_call) = platform.conversation(&bob, &mut carol).await;
    assert_they_talk(&bob_with_carol, &carol_call).await;

    bob_with_alice.transfer_into(&bob_with_carol, "carol").await;
    assert_eq!(bob_with_alice.transferred().await, 200);
    bob_with_alice.ended().await;
    bob_with_carol.ended().await;
    assert_they_talk(&alice_call, &carol_call).await;

    alice_call.hang_up().await;
    carol_call.ended().await;
    platform.wait_for_metric("voip_calls_active_total 0").await;
}

/// The control interface gives Bob's place to Carol.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_transferred_from_the_control_interface() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    let mut grpc = platform.grpc().await;
    let calls = grpc.list_calls(pb::ListCallsRequest::default()).await;
    let id = calls.unwrap().into_inner().calls[0].call_id.clone();
    let transfer = |id: Option<CallId>, by: &str, to: &str| pb::TransferRequest {
        call_id: id,
        transfer_to: Some(SipUri {
            user: to.into(),
            ..Default::default()
        }),
        transferred_by: by.into(),
        ..Default::default()
    };

    let unknown = CallId {
        id: uuid::Uuid::new_v4().to_string(),
        ..Default::default()
    };
    for (request, code) in [
        (transfer(Some(unknown), "", "carol"), tonic::Code::NotFound),
        (transfer(id.clone(), "", "nobody"), tonic::Code::NotFound),
        (transfer(id.clone(), "", ""), tonic::Code::InvalidArgument),
        (transfer(id.clone(), "carol", "carol"), tonic::Code::Aborted),
    ] {
        let refused = grpc.transfer(request.clone()).await.unwrap_err();
        assert_eq!(refused.code(), code, "{request:?}: {refused}");
    }

    grpc.transfer(transfer(id, "bob", "carol")).await.unwrap();
    let carol_call = carol.answer().await;
    bob_call.ended().await;
    assert_they_talk(&alice_call, &carol_call).await;
}
