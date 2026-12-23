use cucumber::{then, when};

use crate::switchboard::{Call, Person, Switchboard};

#[when(expr = "{person} transfers the call to {person}")]
async fn transfers(board: &mut Switchboard, who: Person, to: Person) {
    board.platform().await;
    board.transferring(&who, None).transfer_to(&to.0).await;
}

#[when(expr = "{person} connects {person} with {person}")]
async fn connects(board: &mut Switchboard, who: Person, first: Person, second: Person) {
    board.transferring(&who, Some(&first));
    let (kept, given) = (
        board.conversation_with(&who, &first),
        board.conversation_with(&who, &second),
    );
    kept.transfer_into(given, &second.0).await;
}

#[then(regex = "^([A-Z][a-z]+) is told that the transfer (succeeded|failed)$")]
async fn is_told(board: &mut Switchboard, who: Person, outcome: String) {
    let asked = |call: &&mut Call| call.who == who && call.transferring;
    let call = board.calls.iter_mut().find(asked).expect("no transfer");
    let succeeded = call.line.transferred().await == 200;
    call.transferring = false;
    assert_eq!(succeeded, outcome == "succeeded");
}

#[then(expr = "both calls are over for {person}")]
async fn both_over(board: &mut Switchboard, who: Person) {
    for _ in 0..2 {
        board.take(&who).ended().await;
    }
}
