use std::time::Duration;

use cucumber::{then, when};
use tokio::time::sleep;
use voip_common::proto::sip::{CallState, ListCallsRequest};
use voip_testkit::soon;

use crate::switchboard::{Person, Switchboard};

#[when(expr = "{person} puts {person} on hold")]
async fn puts_on_hold(board: &mut Switchboard, who: Person, other: Person) {
    let (call, theirs) = (
        board.conversation_with(&who, &other),
        board.conversation_with(&other, &who),
    );
    tokio::join!(call.hold(), theirs.held());
}

#[when(expr = "{person} takes {person} back")]
async fn takes_back(board: &mut Switchboard, who: Person, other: Person) {
    let (call, theirs) = (
        board.conversation_with(&who, &other),
        board.conversation_with(&other, &who),
    );
    tokio::join!(call.resume(), theirs.resumed());
}

#[then("the call is on hold")]
async fn is_on_hold(board: &mut Switchboard) {
    becomes(board, CallState::StateHeld).await;
}

#[then("the call is no longer on hold")]
async fn is_not_on_hold(board: &mut Switchboard) {
    becomes(board, CallState::StateAnswered).await;
}

/// Wait until the service shows its only call in this state.
async fn becomes(board: &mut Switchboard, state: CallState) {
    let mut service = board.platform().await.grpc().await;
    soon("the change of state", async {
        loop {
            let calls = service.list_calls(ListCallsRequest::default()).await;
            let calls = calls.unwrap().into_inner().calls;
            assert_eq!(calls.len(), 1);
            if calls[0].state() == state {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}
