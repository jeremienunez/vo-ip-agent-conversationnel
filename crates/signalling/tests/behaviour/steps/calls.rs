use std::time::Duration;

use cucumber::{given, then, when};
use tokio::time::sleep;
use voip_testkit::{assert_they_talk, soon, Codec};

use crate::switchboard::{Person, Switchboard};

// ----- The service and its phones -----

#[given(regex = r"^a service where phones ring for (\d+) seconds?$")]
async fn rings_for(board: &mut Switchboard, seconds: u32) {
    board.set("SIP_RING_TIMEOUT_SECS", seconds);
}

#[given(regex = r"^a service that cuts silent calls after (\d+) seconds?$")]
async fn cuts_after(board: &mut Switchboard, seconds: u32) {
    board.set("SIP_MEDIA_IDLE_TIMEOUT_SECS", seconds);
}

#[given(expr = "the phone of {person} only knows the format {string}")]
async fn only_knows(board: &mut Switchboard, who: Person, format: String) {
    let codec = match format.as_str() {
        "PCMA" => Codec::pcma(),
        "PCMU" => Codec::pcmu(),
        _ => panic!("unknown format: {format}"),
    };
    board.adjust(&who, |phone| phone.codecs(&[codec]));
}

// ----- What people do -----

#[given(expr = "{person} and {person} are in conversation")]
#[when(expr = "{person} and {person} are in conversation")]
async fn converse(board: &mut Switchboard, caller: Person, callee: Person) {
    board.dial(&caller, &callee).await;
    board.answer(&callee, 0).await;
}

#[when(expr = "{person} calls {person}")]
async fn calls(board: &mut Switchboard, caller: Person, callee: Person) {
    board.dial(&caller, &callee).await;
}

#[when(expr = "{person} answers")]
async fn answers(board: &mut Switchboard, who: Person) {
    board.answer(&who, 0).await;
}

#[when(expr = "{person} answers on the second phone")]
async fn answers_elsewhere(board: &mut Switchboard, who: Person) {
    board.answer(&who, 1).await;
}

#[when(expr = "{person} declines, being busy")]
async fn declines(board: &mut Switchboard, who: Person) {
    board.phones(&who).await[0].refuse(486).await;
}

#[when(expr = "{person} hangs up")]
async fn hangs_up(board: &mut Switchboard, who: Person) {
    board.take(&who).hang_up().await;
}

#[when(expr = "{person} presses the keys {string}")]
async fn presses(board: &mut Switchboard, who: Person, keys: String) {
    let call = board.conversation(&who);
    for key in keys.chars() {
        call.press(key).await;
    }
}

#[when(expr = "nobody is heard for {int} seconds")]
async fn silence(_board: &mut Switchboard, seconds: u64) {
    sleep(Duration::from_secs(seconds)).await;
}

// ----- What they notice -----

#[then(expr = "the phone of {person} rings")]
#[then(expr = "both phones of {person} ring")]
async fn rings(board: &mut Switchboard, who: Person) {
    board.ring(&who).await;
}

#[then(expr = "the phone of {person} stops ringing")]
#[then(expr = "the first phone of {person} stops ringing")]
async fn stops_ringing(board: &mut Switchboard, who: Person) {
    board.take_from(&who, 0).ended().await;
}

#[then(expr = "{person} and {person} hear each other")]
async fn hear_each_other(board: &mut Switchboard, first: Person, second: Person) {
    assert_they_talk(board.conversation(&first), board.conversation(&second)).await;
}

#[then(expr = "{person} receives the keys {string}")]
async fn receives(board: &mut Switchboard, who: Person, keys: String) {
    let call = board.conversation(&who);
    soon("the keys", async {
        while call.keys_heard() != keys {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[then(regex = "^([A-Z][a-z]+) is told that the (person|audio) (.+)$")]
async fn is_told(board: &mut Switchboard, who: Person, subject: String, reason: String) {
    let status = match (subject.as_str(), reason.as_str()) {
        ("person", "is busy") => 486,
        ("person", "is unavailable") => 480,
        ("person", "does not exist") => 404,
        ("audio", "must be encrypted") => 488,
        _ => panic!("unknown reason: {reason}"),
    };
    assert_eq!(board.take(&who).answered().await, Err(status));
}

#[then(expr = "the call is over for {person}")]
async fn is_over(board: &mut Switchboard, who: Person) {
    board.take(&who).ended().await;
}

#[then(expr = "the call is recorded as {string}")]
async fn is_recorded(board: &mut Switchboard, outcome: String) {
    let line = format!("voip_calls_total{{outcome=\"{outcome}\"}} 1");
    board.platform().await.wait_for_metric(&line).await;
}
