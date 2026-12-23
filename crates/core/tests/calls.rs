//! Life of a call, seen from the two phones.

mod support;

use std::time::Duration;

use support::{address, World};
use tokio::time::sleep;
use voip_core::domain::CallState;
use voip_core::ports::{CallEvent, LineEvent};
use voip_core::CoreError;

#[tokio::test(start_paused = true)]
async fn a_call_is_answered_then_ended_by_the_caller() {
    let world = World::new(&["bob"]);
    let id = world.dial("alice", "bob").await;
    world.event("bob", LineEvent::Ringing).await;
    world.answer("bob").await;
    assert_eq!(
        world.done(),
        [
            "ring bob for alice with offer2",
            "ringing alice",
            "answer alice with answer1"
        ]
    );
    assert_eq!(world.media.last_connection(), Some((1, 2)));
    assert_eq!(world.calls.conversations(), 1);
    assert_eq!(world.calls.quality(id).unwrap().callee.packets_received, 2);

    world.hang_up("alice").await;
    world.assert_over(id, None, "caller hung up");
    assert!(world.done().contains(&"hang up bob".to_string()));
    assert_eq!(world.last(id).quality.unwrap().caller.packets_received, 1);
    assert_eq!(
        world.events(),
        [
            CallEvent::Started,
            CallEvent::Ringing,
            CallEvent::Answered,
            CallEvent::Ended
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn unreachable_people_are_told_apart() {
    let world = World::new(&[]);
    for (callee, status, reason) in [
        ("bob", 480, "callee is not registered"),
        ("nobody", 404, "unknown subscriber"),
        ("broken", 500, "account store unavailable"),
    ] {
        let id = world.dial("alice", callee).await;
        assert_eq!(world.done(), [format!("refuse alice {status}")]);
        world.assert_over(id, Some(status), reason);
    }
}

#[tokio::test(start_paused = true)]
async fn every_phone_rings_and_the_first_answer_wins() {
    let world = World::new(&["bob"]);
    world.add_phone("bob", "mobile");
    let id = world.dial("alice", "bob").await;
    world.forget();
    world.answer("bob-2").await;
    assert_eq!(world.done(), ["hang up bob", "answer alice with answer1"]);
    // The refusal that follows the cancellation changes nothing.
    world.refuse("bob", 487).await;
    assert_eq!(world.last(id).state, CallState::Answered);
}

#[tokio::test(start_paused = true)]
async fn the_most_useful_refusal_reaches_the_caller() {
    let world = World::new(&["bob"]);
    world.add_phone("bob", "mobile");
    let id = world.dial("alice", "bob").await;
    world.refuse("bob", 486).await;
    assert!(world.last(id).ended_at.is_none(), "the other phone rings");
    world.refuse("bob-2", 480).await;
    world.assert_over(id, Some(486), "refused");

    // Someone who refuses everywhere stops all their phones.
    let id = world.dial("alice", "bob").await;
    world.forget();
    world.refuse("bob-3", 603).await;
    world.assert_over(id, Some(603), "declined");
    assert_eq!(world.done(), ["hang up bob-4", "refuse alice 603"]);
}

#[tokio::test(start_paused = true)]
async fn ringing_stops_after_a_while_or_when_the_caller_gives_up() {
    let world = World::new(&["bob"]);
    let id = world.dial("alice", "bob").await;
    sleep(Duration::from_secs(31)).await;
    world.assert_over(id, Some(480), "no answer");
    assert!(world.done().contains(&"hang up bob".to_string()));

    let id = world.dial("alice", "bob").await;
    world.refuse("alice", 487).await;
    world.assert_over(id, Some(487), "caller hung up");
    assert!(world.done().contains(&"hang up bob-2".to_string()));

    // The caller leaves at the very moment of the answer.
    world.lines.gone.lock().push("alice".into());
    let id = world.dial("alice", "bob").await;
    world.answer("bob-3").await;
    world.assert_over(id, Some(487), "caller hung up");
}

#[tokio::test(start_paused = true)]
async fn phones_without_common_audio_do_not_talk() {
    let world = World::new(&["bob"]);
    let id = world
        .dial_on("alice", "alice", "bob", Some("unusable"))
        .await;
    assert_eq!(world.done(), ["refuse alice 488"]);
    world.assert_over(id, Some(488), "no codec in common");

    let id = world.dial("alice", "bob").await;
    let sdp = Some("unusable".to_string());
    world.event("bob", LineEvent::Answered { sdp }).await;
    world.assert_over(id, Some(488), "no codec in common");
    assert!(world.done().contains(&"hang up bob".to_string()));
}

#[tokio::test(start_paused = true)]
async fn a_call_without_description_gets_a_proposal() {
    let world = World::new(&["bob"]);
    world.dial_on("alice", "alice", "bob", None).await;
    world.answer("bob").await;
    assert!(world.done().contains(&"answer alice with offer1".into()));
    let sdp = "answer".to_string();
    world.event("alice", LineEvent::MediaAnswered { sdp }).await;
    assert_eq!(world.media.last_connection(), Some((1, 2)));
}

#[tokio::test(start_paused = true)]
async fn holding_and_resuming_reaches_the_other_phone() {
    let world = World::new(&["bob"]);
    let id = world.talk("alice", "bob").await;
    world.change("alice", "hold").await;
    assert_eq!(
        world.done(),
        ["offer bob offer2", "accept alice with answer1"]
    );
    assert_eq!(world.last(id).state, CallState::Held);
    world.change("alice", "talk again").await;
    assert_eq!(world.last(id).state, CallState::Answered);
    let events = world.events();
    assert_eq!(
        events[events.len() - 2..],
        [CallEvent::Held, CallEvent::Resumed]
    );
}

#[tokio::test(start_paused = true)]
async fn a_sign_of_life_does_not_disturb_the_other_phone() {
    let world = World::new(&["bob"]);
    world.talk("alice", "bob").await;
    world.change("bob", "same").await;
    assert_eq!(world.done(), ["accept bob with answer2"]);
    // Nor does a change that this server cannot carry end the call.
    world.change("bob", "unusable").await;
    assert_eq!(world.done(), ["refuse change of bob 488"]);
    // A phone can ask for a proposal.
    world
        .event("bob", LineEvent::MediaOffered { sdp: None })
        .await;
    assert_eq!(world.done(), ["accept bob with offer2"]);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_refuses_a_change_keeps_the_call() {
    let world = World::new(&["bob"]);
    let id = world.talk("alice", "bob").await;
    world.lines.stubborn.lock().push("bob".into());
    world.change("alice", "other codec").await;
    assert_eq!(
        world.done(),
        ["offer bob offer2", "accept alice with answer1"]
    );
    assert_eq!(world.last(id).state, CallState::Answered);
}

#[tokio::test(start_paused = true)]
async fn keys_pressed_are_passed_on() {
    let world = World::new(&["bob"]);
    world.talk("alice", "bob").await;
    let info = LineEvent::Info {
        content_type: "application/dtmf-relay".into(),
        body: b"Signal=5".to_vec(),
    };
    world.event("alice", info).await;
    assert_eq!(world.done(), ["info bob application/dtmf-relay Signal=5"]);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_disappeared_does_not_hold_the_other_one() {
    let world = World::new(&["bob"]);
    let id = world.talk("alice", "bob").await;
    world.lines.unplugged.lock().push("bob".into());
    for key in ["1", "2", "3", "4", "5"] {
        let content_type = "application/dtmf-relay".to_string();
        let body = key.into();
        let key = LineEvent::Info { content_type, body };
        world.event("alice", key).await;
    }
    world.hang_up("alice").await;
    sleep(Duration::from_secs(3)).await;
    world.assert_over(id, None, "caller hung up");
}

#[tokio::test(start_paused = true)]
async fn calls_that_last_or_go_silent_are_cut() {
    let world = World::new(&["bob"]);
    let id = world.talk("alice", "bob").await;
    sleep(Duration::from_secs(3601)).await;
    world.assert_over(id, None, "maximum duration reached");

    let id = world.dial("alice", "bob").await;
    world.answer("bob-2").await;
    world.change("alice", "hold").await;
    *world.media.silent.lock() = true;
    sleep(Duration::from_secs(5)).await;
    assert!(
        world.last(id).ended_at.is_none(),
        "silence is normal on hold"
    );
    world.change("alice", "talk again").await;
    sleep(Duration::from_secs(5)).await;
    world.assert_over(id, None, "no audio received");
}

#[tokio::test(start_paused = true)]
async fn the_service_can_place_a_call() {
    let world = World::new(&["alice", "bob"]);
    let id = world
        .calls
        .place(address("alice"), address("bob"))
        .await
        .unwrap();
    world.settle().await;
    assert_eq!(world.done(), ["ring alice for bob with offer1"]);
    world.answer("alice").await;
    assert_eq!(world.done(), ["ring bob for alice with offer2"]);
    // Alice cannot hold a call that did not start.
    world.change("alice", "hold").await;
    assert_eq!(world.done(), ["refuse change of alice 491"]);
    world.answer("bob").await;
    assert_eq!(world.media.last_connection(), Some((1, 2)));
    assert_eq!(world.last(id).state, CallState::Answered);

    world.calls.end(id, "requested by the API").unwrap();
    world.settle().await;
    world.assert_over(id, None, "requested by the API");
    assert_eq!(
        world.calls.end(id, "again"),
        Err(CoreError::UnknownCall(id))
    );
}

#[tokio::test(start_paused = true)]
async fn a_placed_call_can_fail_on_either_side() {
    let world = World::new(&["alice", "bob"]);
    let error = world
        .calls
        .place(address("alice"), address("nobody"))
        .await
        .unwrap_err();
    let CoreError::Unreachable { status, reason } = error else {
        panic!("{error}")
    };
    assert_eq!(
        (status, reason.as_str()),
        (404, "nobody: unknown subscriber")
    );

    let place = || world.calls.place(address("alice"), address("bob"));
    let id = place().await.unwrap();
    world.settle().await;
    world.answer("alice").await;
    world.refuse("bob", 486).await;
    world.assert_over(id, Some(486), "refused");
    assert!(world.done().contains(&"hang up alice".to_string()));
}

#[tokio::test(start_paused = true)]
async fn stopping_hangs_up_everyone_and_refuses_the_rest() {
    let world = World::new(&["alice", "bob"]);
    let talking = world.talk("carol", "bob").await;
    let ringing = world.dial("dave", "alice").await;
    world.calls.shut_down(Duration::from_secs(5)).await;
    world.assert_over(talking, None, "service stopping");
    world.assert_over(ringing, Some(487), "service stopping");
    assert!(world.calls.is_closing());
    let refused = world.calls.place(address("alice"), address("bob")).await;
    assert_eq!(refused, Err(CoreError::Stopping));
}

/// Nothing prevents a call from arriving just as the service starts to stop.
#[tokio::test(start_paused = true)]
async fn a_call_that_arrives_too_late_does_not_hold_the_stop() {
    let world = World::new(&["bob"]);
    world.calls.shut_down(Duration::from_secs(5)).await;
    let late = world.dial("alice", "bob").await;
    world.assert_over(late, Some(487), "service stopping");
}
