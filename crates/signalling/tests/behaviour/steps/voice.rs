use cucumber::{then, when};
use voip_testkit::{assert_clear, exchange_voices, Voice};

use crate::switchboard::{Person, Switchboard};

#[when(expr = "{person} speaks French while {person} speaks English")]
async fn speak(board: &mut Switchboard, first: Person, second: Person) {
    let (one, two) = (board.conversation(&first), board.conversation(&second));
    let voices = exchange_voices((one, Voice::French), (two, Voice::English));
    let (by_first, by_second) = voices.await;
    board.heard = vec![(first, by_first), (second, by_second)];
}

#[then(regex = "^([A-Z][a-z]+) hears the (French|English) voice clearly$")]
async fn hears(board: &mut Switchboard, who: Person, language: String) {
    let voice = match language.as_str() {
        "French" => Voice::French,
        _ => Voice::English,
    };
    let heard = board.heard.iter().find(|(person, _)| *person == who);
    let (_, samples) = heard.expect("nobody spoke to this person");
    assert_clear(voice, samples);
}
