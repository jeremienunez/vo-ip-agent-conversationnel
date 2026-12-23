use cucumber::{given, then, when};
use voip_testkit::PhoneSettings;

use crate::switchboard::{Person, Switchboard};

#[given(expr = "{person} has a registered phone")]
#[given(expr = "{person} has a second registered phone")]
async fn has_a_phone(board: &mut Switchboard, who: Person) {
    board.equip(PhoneSettings::of(&who.0));
}

#[given(expr = "{person} and {person} have a registered phone")]
async fn have_a_phone(board: &mut Switchboard, first: Person, second: Person) {
    board.equip(PhoneSettings::of(&first.0));
    board.equip(PhoneSettings::of(&second.0));
}

#[given(expr = "a service that blocks after {int} wrong passwords")]
async fn blocks_after(board: &mut Switchboard, failures: u32) {
    board.set("SIP_AUTH_MAX_FAILURES", failures);
}

async fn register(board: &mut Switchboard, settings: PhoneSettings) {
    let phone = board.platform().await.phone(settings).await;
    board.registration = Some(phone.register().await);
}

#[when(expr = "{person} registers with the right password")]
async fn registers(board: &mut Switchboard, who: Person) {
    register(board, PhoneSettings::of(&who.0)).await;
}

#[when(expr = "{person} registers with the password {string}")]
async fn registers_with(board: &mut Switchboard, who: Person, password: String) {
    register(board, PhoneSettings::of(&who.0).password(&password)).await;
}

#[when(expr = "{person} registers with the password {string} {int} times")]
async fn insists(board: &mut Switchboard, who: Person, password: String, times: u32) {
    for _ in 0..times {
        registers_with(board, who.clone(), password.clone()).await;
    }
}

#[when(expr = "{person} registers as {person} with the password of {person}")]
async fn registers_as(board: &mut Switchboard, who: Person, claimed: Person, owner: Person) {
    let own = PhoneSettings::of(&owner.0).password;
    let settings = PhoneSettings::of(&claimed.0).login(&who.0).password(&own);
    register(board, settings).await;
}

#[when(expr = "{person} turns the phone off")]
async fn turns_off(board: &mut Switchboard, who: Person) {
    assert_eq!(board.phones(&who).await[0].unregister().await, 200);
}

#[then("the registration is accepted")]
async fn accepted(board: &mut Switchboard) {
    assert_eq!(board.registration, Some(200));
}

#[then(regex = "^the registration is refused because (.+)$")]
async fn refused(board: &mut Switchboard, reason: String) {
    let status = match reason.as_str() {
        "the identity is not proven" => 401,
        "it is forbidden" => 403,
        "of too many attempts" => 503,
        _ => panic!("unknown reason: {reason}"),
    };
    assert_eq!(board.registration, Some(status));
}
