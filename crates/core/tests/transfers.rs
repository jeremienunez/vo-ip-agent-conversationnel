//! One party leaves their place to someone else.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use support::{address, World};
use tokio::time::sleep;
use uuid::Uuid;
use voip_core::domain::{CallState, Transfer};
use voip_core::ports::{CallEvent, DialogName, LineEvent};
use voip_core::CoreError;

/// Ask, from the phone on `line`, to send the other party to `target`.
async fn refer(world: &World, line: &str, target: &str, replaces: Option<&str>) {
    let name = |line: &str| DialogName {
        call_id: "abc@phone".into(),
        service_tag: line.into(),
        phone_tag: "tag".into(),
    };
    let request = LineEvent::TransferRequested {
        target: address(target),
        replaces: replaces.map(name),
    };
    world.event(line, request).await;
}

fn assert_transferred(world: &World, id: Uuid, by: &str, to: &str) {
    let call = world.last(id);
    assert_eq!(call.state, CallState::Answered);
    let transfer = Transfer {
        by: address(by),
        to: address(to),
    };
    assert_eq!(call.transfer, Some(transfer));
    assert!(world.events().contains(&CallEvent::Transferred));
}

#[tokio::test(start_paused = true)]
async fn a_phone_sends_its_correspondent_to_someone_else() {
    let world = World::new(&["bob", "carol"]);
    let id = world.talk("alice", "bob").await;
    refer(&world, "bob", "carol", None).await;
    world.event("carol", LineEvent::Ringing).await;
    assert_eq!(
        world.done(),
        [
            "ring carol for alice with offer3",
            "report bob 100",
            "report bob 180"
        ]
    );
    world.answer("carol").await;
    assert_eq!(world.done(), ["report bob 200", "hang up bob"]);
    assert_eq!(world.media.last_connection(), Some((1, 3)));
    assert_transferred(&world, id, "bob", "carol");

    // The late goodbye of bob changes nothing.
    world.hang_up("bob").await;
    assert!(world.last(id).ended_at.is_none());
    world.hang_up("alice").await;
    world.assert_over(id, None, "caller hung up");
    assert!(world.done().contains(&"hang up carol".to_string()));
}

/// The phone keeps the last report as the outcome.
#[tokio::test(start_paused = true)]
async fn reports_never_overtake_each_other() {
    let world = World::new(&["bob", "carol"]);
    *world.lines.slow_reports.lock() = true;
    world.talk("alice", "bob").await;

    refer(&world, "bob", "nobody", None).await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(world.done(), ["report bob 100", "report bob 404"]);

    refer(&world, "bob", "carol", None).await;
    world.event("carol", LineEvent::Ringing).await;
    world.answer("carol").await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(
        world.done(),
        [
            "ring carol for alice with offer3",
            "report bob 100",
            "report bob 180",
            "report bob 200",
            "hang up bob"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn someone_on_hold_is_taken_back_by_the_new_party() {
    let world = World::new(&["bob", "carol"]);
    let id = world.talk("alice", "bob").await;
    world.change("bob", "hold").await;
    world.forget();
    refer(&world, "bob", "carol", None).await;
    world.answer("carol").await;
    assert!(world.done().contains(&"offer alice offer1".to_string()));
    assert_transferred(&world, id, "bob", "carol");
}

#[tokio::test(start_paused = true)]
async fn phones_that_agreed_on_different_codecs_negotiate_again() {
    let world = World::new(&["bob", "carol"]);
    world.talk("alice", "bob").await;
    refer(&world, "bob", "carol", None).await;
    world.forget();
    *world.media.incompatible.lock() = true;
    world.answer("carol").await;
    let done = world.done();
    assert!(done.contains(&"offer alice offer1".to_string()), "{done:?}");
    assert!(done.contains(&"offer carol offer3".to_string()), "{done:?}");
}

#[tokio::test(start_paused = true)]
async fn a_failed_transfer_gives_the_conversation_back() {
    let world = World::new(&["bob", "carol"]);
    let id = world.talk("alice", "bob").await;
    refer(&world, "bob", "nobody", None).await;
    assert_eq!(world.done(), ["report bob 100", "report bob 404"]);

    refer(&world, "bob", "carol", None).await;
    world.refuse("carol", 486).await;
    assert!(world.done().contains(&"report bob 486".to_string()));

    refer(&world, "bob", "carol", None).await;
    sleep(Duration::from_secs(31)).await;
    let done = world.done();
    assert!(done.contains(&"hang up carol-2".to_string()), "{done:?}");
    assert!(done.contains(&"report bob 480".to_string()), "{done:?}");
    assert_eq!(world.last(id).state, CallState::Answered);
    assert_eq!(world.media.open_count(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_one_who_leaves_does_not_have_to_wait() {
    let world = World::new(&["bob", "carol"]);
    let id = world.talk("alice", "bob").await;
    refer(&world, "bob", "carol", None).await;
    world.hang_up("bob").await;
    assert!(world.last(id).ended_at.is_none());
    // Alice, alone for a moment, cannot change anything.
    world.change("alice", "hold").await;
    assert!(world.done().contains(&"refuse change of alice 491".into()));
    world.answer("carol").await;
    assert_transferred(&world, id, "bob", "carol");

    // Same thing, but nobody comes: there is no conversation to return to.
    refer(&world, "carol", "bob", None).await;
    world.hang_up("carol").await;
    world.refuse("bob-2", 486).await;
    world.assert_over(id, None, "transfer failed: refused");
}

#[tokio::test(start_paused = true)]
async fn the_transfer_stops_when_the_other_party_leaves() {
    let world = World::new(&["bob", "carol"]);
    let id = world.talk("alice", "bob").await;
    refer(&world, "bob", "carol", None).await;
    world.hang_up("alice").await;
    world.assert_over(id, None, "caller hung up");
    let done = world.done();
    assert!(done.contains(&"hang up carol".to_string()), "{done:?}");
    assert!(done.contains(&"hang up bob".to_string()), "{done:?}");
}

#[tokio::test(start_paused = true)]
async fn one_transfer_at_a_time() {
    let world = World::new(&["bob", "carol", "dave"]);
    world.talk("alice", "bob").await;
    refer(&world, "bob", "carol", None).await;
    world.forget();
    refer(&world, "alice", "dave", None).await;
    assert_eq!(world.done(), ["report alice 100", "report alice 480"]);
}

#[tokio::test(start_paused = true)]
async fn the_service_can_transfer_a_call() {
    let world = World::new(&["bob", "carol"]);
    let id = world.dial("alice", "bob").await;
    let transfer = |by: Option<&'static str>, to| world.calls.transfer(id, by, address(to));
    let too_early = transfer(None, "carol").await;
    assert!(matches!(too_early, Err(CoreError::WrongStage(_))));
    world.answer("bob").await;

    let unknown = transfer(None, "nobody").await;
    assert!(matches!(
        unknown,
        Err(CoreError::Unreachable { status: 404, .. })
    ));
    let stranger = transfer(Some("dave"), "carol").await;
    assert!(matches!(stranger, Err(CoreError::WrongStage(_))));

    world.forget();
    transfer(Some("alice"), "carol").await.unwrap();
    world.settle().await;
    world.answer("carol").await;
    // The phone of alice asked for nothing: it receives no report.
    assert_eq!(
        world.done(),
        ["ring carol for bob with offer3", "hang up alice"]
    );
    assert_transferred(&world, id, "alice", "carol");
}

#[tokio::test(start_paused = true)]
async fn two_calls_become_one() {
    let world = World::new(&["bob", "carol"]);
    // Bob answers alice, holds her, and calls carol to announce her.
    let first = world.talk("alice", "bob").await;
    world.change("bob", "hold").await;
    let second = world
        .dial_on("bob-second", "bob", "carol", Some("offer"))
        .await;
    world.answer("carol").await;
    world.forget();

    refer(&world, "bob", "carol", Some("bob-second")).await;
    world.assert_over(second, None, "transferred");
    assert_transferred(&world, first, "bob", "carol");
    assert_eq!(world.media.last_connection(), Some((1, 4)));
    assert_eq!(world.media.open_count(), 2);
    let done = world.done();
    for action in [
        "offer alice offer1",
        "report bob 200",
        "hang up bob",
        "hang up bob-second",
    ] {
        assert!(done.contains(&action.to_string()), "{action}: {done:?}");
    }
    assert!(!done.contains(&"hang up carol".to_string()), "{done:?}");

    // Carol now belongs to the first call.
    world.hang_up("carol").await;
    world.assert_over(first, None, "callee hung up");
}

#[tokio::test(start_paused = true)]
async fn nobody_can_take_the_call_of_someone_else() {
    let world = World::new(&["bob", "carol", "dave"]);
    let first = world.talk("alice", "bob").await;
    let second = world.talk("dave", "carol").await;
    refer(&world, "bob", "carol", Some("dave")).await;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(world.done(), ["report bob 100", "report bob 480"]);
    // Nor join a call to itself, or a call that does not exist.
    refer(&world, "bob", "carol", Some("bob")).await;
    refer(&world, "bob", "carol", Some("unknown")).await;
    sleep(Duration::from_secs(3)).await;
    let done = world.done();
    assert!(done.contains(&"report bob 480".to_string()), "{done:?}");
    assert!(done.contains(&"report bob 481".to_string()), "{done:?}");
    for id in [first, second] {
        assert_eq!(world.last(id).state, CallState::Answered);
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_that_still_rings_cannot_be_joined() {
    let world = World::new(&["bob", "carol"]);
    world.talk("alice", "bob").await;
    world
        .dial_on("bob-second", "bob", "carol", Some("offer"))
        .await;
    world.forget();
    refer(&world, "bob", "carol", Some("bob-second")).await;
    assert_eq!(world.done(), ["report bob 100", "report bob 481"]);
}
