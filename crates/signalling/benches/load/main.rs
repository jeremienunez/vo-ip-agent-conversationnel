//! What can one server carry, and does it last?
//!
//! ```sh
//! make load                             # everything
//! make load ONLY=conversations          # one measurement
//! make load ONLY=endurance SECONDS=600  # for longer
//! ```
//!
//! | File            | Question                                             |
//! |-----------------|------------------------------------------------------|
//! | `conversations` | How many people can talk before the audio suffers?   |
//! | `calls`         | How many calls can start and end every second?       |
//! | `registrations` | What if every phone comes back at once?              |
//! | `attack`        | Are the subscribers served while strangers insist?   |
//! | `endurance`     | Does the memory stop growing?                        |
//! | `phones`        | The phones that call, answer and talk                |
//! | `meter`         | What the server consumes meanwhile, and the results  |
//!
//! The server runs on its own, as in production: what it consumes is measured
//! apart from the phones. They share the machine all the same: with another one
//! for them, it would carry more. The program fails when a promise is broken.

mod attack;
mod calls;
mod conversations;
mod endurance;
mod meter;
mod phones;
mod registrations;

use std::time::Duration;

/// The optimised server.
const PROGRAM: &str = env!("CARGO_BIN_EXE_voip-signalling");

#[tokio::main]
async fn main() {
    // One socket per call and per phone.
    #[cfg(unix)]
    voip_signalling::open_files::allow_as_many_as_possible();

    // Cargo adds options of its own.
    let arguments = std::env::args().skip(1);
    let mut arguments = arguments.filter(|argument| !argument.starts_with("--"));
    let only = arguments.next().unwrap_or_else(|| "everything".into());
    let seconds = arguments.next().map(|value| {
        let seconds = value.parse().expect("the duration is a number of seconds");
        Duration::from_secs(seconds)
    });
    let or = |default| seconds.unwrap_or(Duration::from_secs(default));

    let wanted = |name| only == name || only == "everything";
    let mut known = false;
    if wanted("conversations") {
        conversations::measure(or(5)).await;
        known = true;
    }
    if wanted("calls") {
        calls::measure(or(10)).await;
        known = true;
    }
    if wanted("registrations") {
        registrations::measure(or(5)).await;
        known = true;
    }
    if wanted("attack") {
        attack::measure(or(10)).await;
        known = true;
    }
    if wanted("endurance") {
        endurance::measure(or(120)).await;
        known = true;
    }
    assert!(known, "`{only}` is not a measurement");
}
