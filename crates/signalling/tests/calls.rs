//! Calls between two phones, from the first ring to the end.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use tokio::time::sleep;

use voip_common::proto::sip as pb;
use voip_testkit::{assert_they_talk, Codec, PhoneSettings, Platform};

#[tokio::test(flavor = "multi_thread")]
async fn two_registered_phones_talk_to_each_other() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_they_talk(&alice_call, &bob_call).await;

    let mut grpc = platform.grpc().await;
    let calls = grpc.list_calls(pb::ListCallsRequest::default()).await;
    let calls = calls.unwrap().into_inner().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].state(), pb::CallState::StateAnswered);
    assert_eq!(calls[0].from.as_ref().unwrap().user, "alice");
    assert_eq!(calls[0].to.as_ref().unwrap().user, "bob");
    assert_eq!(calls[0].codecs[0].name, "PCMU");
    let quality = calls[0].qos.as_ref().unwrap();
    assert!(quality.packets_received > 0, "{quality:?}");
    assert!(quality.packet_loss_percent < 5.0, "{quality:?}");

    alice_call.hang_up().await;
    bob_call.ended().await;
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
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;

    bob_call.hang_up().await;
    alice_call.ended().await;
    platform
        .wait_for_metric("voip_calls_total{outcome=\"completed\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn phones_with_different_codecs_are_converted() {
    let platform = Platform::start().await;
    let only = |user, codec| PhoneSettings::of(user).codecs(&[codec]);
    let alice = platform.registered_with(only("alice", Codec::pcma())).await;
    let mut bob = platform.registered_with(only("bob", Codec::pcmu())).await;

    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_eq!(alice_call.codec(), "PCMA");
    assert_eq!(bob_call.codec(), "PCMU");
    assert_they_talk(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codec_that_the_server_does_not_know_is_left_to_the_phones() {
    let platform = Platform::start().await;
    let opus = Codec::new(111, "opus", 48000);
    let with_opus = |user| PhoneSettings::of(user).codecs(&[opus.clone(), Codec::pcmu()]);
    let alice = platform.registered_with(with_opus("alice")).await;
    let mut bob = platform.registered_with(with_opus("bob")).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_eq!(alice_call.codec(), "opus");
    assert_eq!(bob_call.codec(), "opus");
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_that_cannot_be_connected_are_refused_with_the_right_status() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    assert_eq!(alice.refused("nobody").await, 404);
    assert_eq!(alice.refused("carol").await, 480);

    let (status, ()) = tokio::join!(alice.refused("bob"), bob.refuse(486));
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

    let (status, bob_call) = tokio::join!(alice.refused("bob"), bob.ringing());
    assert_eq!(status, 480);
    bob_call.ended().await;
    platform
        .wait_for_metric("voip_calls_total{outcome=\"no_answer\"} 1")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_who_gives_up_stops_the_ringing() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;

    let alice_call = alice.dial("bob").await;
    let bob_call = bob.ringing().await;
    alice_call.hang_up().await;
    bob_call.ended().await;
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

    let alice_call = alice.dial("bob").await;
    let (desk_call, mobile_call) = tokio::join!(desk.ringing(), mobile.ringing());
    desk_call.accept().await;
    alice_call.answered().await.unwrap();
    mobile_call.ended().await;
    assert_they_talk(&alice_call, &desk_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hold_and_resume_reach_the_other_party() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    let mut grpc = platform.grpc().await;
    let mut state = async || {
        let list = grpc.list_calls(pb::ListCallsRequest::default()).await;
        list.unwrap().into_inner().calls[0].state()
    };

    tokio::join!(alice_call.hold(), bob_call.held());
    assert_eq!(state().await, pb::CallState::StateHeld);
    tokio::join!(alice_call.resume(), bob_call.resumed());
    sleep(Duration::from_millis(100)).await;
    assert_eq!(state().await, pb::CallState::StateAnswered);
    assert_they_talk(&alice_call, &bob_call).await;

    // The other party can do the same.
    tokio::join!(bob_call.hold(), alice_call.held());
    tokio::join!(bob_call.resume(), alice_call.resumed());
    assert_they_talk(&alice_call, &bob_call).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_keys_pressed_reach_the_other_party() {
    let platform = Platform::start().await;
    // The two phones do not number the events the same way.
    let numbered = |user, number| {
        PhoneSettings::of(user).codecs(&[Codec::pcmu(), Codec::telephone_event(number)])
    };
    let alice = platform.registered_with(numbered("alice", 101)).await;
    let mut bob = platform.registered_with(numbered("bob", 96)).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    // The relay only listens to phones that speak.
    assert_they_talk(&alice_call, &bob_call).await;
    for key in "42#".chars() {
        alice_call.press(key).await;
    }
    bob_call.press('7').await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(bob_call.keys_heard(), "42#");
    assert_eq!(alice_call.keys_heard(), "7");

    // Some phones send them as messages.
    let signal = b"Signal=5\r\nDuration=160\r\n".to_vec();
    let info = alice_call.leg().send_info("application/dtmf-relay", signal);
    info.await.unwrap();
    let received = |event: &voip_testkit::LegEvent| matches!(event, voip_testkit::LegEvent::Info { body, .. } if body.starts_with(b"Signal=5"));
    bob_call.wait_for("the key", received).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_where_nobody_is_heard_any_more_is_cut() {
    let platform = Platform::start_with(&[("SIP_MEDIA_IDLE_TIMEOUT_SECS", "1")]).await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_they_talk(&alice_call, &bob_call).await;
    tokio::join!(alice_call.ended(), bob_call.ended());
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_service_hangs_up_the_calls() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    tokio::join!(
        platform.service.shut_down(),
        alice_call.ended(),
        bob_call.ended()
    );
}
