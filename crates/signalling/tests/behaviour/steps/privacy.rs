use cucumber::{given, then};
use voip_testkit::{PhoneSettings, Protocol};

use crate::switchboard::{Person, Switchboard};

#[given("a service that demands encrypted audio")]
async fn demands_encryption(board: &mut Switchboard) {
    board.set("MEDIA_ENCRYPTION", "required");
}

#[given(expr = "{person} has a phone on a secure connection")]
async fn has_a_secure_phone(board: &mut Switchboard, who: Person) {
    let phone = PhoneSettings::of(&who.0).protocol(Protocol::Tls);
    board.equip(phone.encrypted());
}

#[given(expr = "{person} and {person} have a phone on a secure connection")]
async fn have_a_secure_phone(board: &mut Switchboard, first: Person, second: Person) {
    has_a_secure_phone(board, first).await;
    has_a_secure_phone(board, second).await;
}

#[then(expr = "the audio of {person} is encrypted")]
async fn is_encrypted(board: &mut Switchboard, who: Person) {
    assert!(board.conversation(&who).is_encrypted());
}

#[then(expr = "the audio of {person} is not encrypted")]
async fn is_clear(board: &mut Switchboard, who: Person) {
    assert!(!board.conversation(&who).is_encrypted());
}
