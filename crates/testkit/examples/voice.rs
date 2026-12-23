//! Listen to a call: two recorded voices speak at the same time, and what each
//! party heard is written in a folder.
//!
//! ```sh
//! cargo run -p voip-testkit --example voice -- /tmp/call
//! ```
//!
//! The call takes the longest way through the server: Alice is on a secure
//! connection and Bob is not, and their phones use different audio formats.

use std::path::PathBuf;

use voip_testkit::{exchange_voices, fidelity, save, Codec, PhoneSettings, Platform};
use voip_testkit::{Protocol, Voice};

#[tokio::main]
async fn main() {
    let folder = std::env::args().nth(1).expect("usage: voice <folder>");
    let folder = PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();

    let platform = Platform::start().await;
    let alice = PhoneSettings::of("alice").codecs(&[Codec::pcma()]);
    let alice = alice.protocol(Protocol::Tls).encrypted();
    let alice = platform.registered_with(alice).await;
    let bob = PhoneSettings::of("bob").codecs(&[Codec::pcmu()]);
    let mut bob = platform.registered_with(bob).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    for (who, call) in [("Alice", &alice_call), ("Bob", &bob_call)] {
        let encrypted = if call.is_encrypted() {
            "encrypted"
        } else {
            "clear"
        };
        println!("{who}: {}, {encrypted}", call.codec());
    }

    let (french, english) = (Voice::French, Voice::English);
    let (by_alice, by_bob) = exchange_voices((&alice_call, french), (&bob_call, english)).await;
    for (who, from, voice, heard) in [
        ("bob", "alice", french, by_bob),
        ("alice", "bob", english, by_alice),
    ] {
        let said = voice.samples();
        save(&folder.join(format!("{from}-says.wav")), &said).unwrap();
        save(&folder.join(format!("{who}-hears.wav")), &heard).unwrap();
        let (received, sent) = (heard.len() / 160, said.len() / 160);
        let fidelity = fidelity(&said, &heard);
        println!("{who} hears {from}: {received} packets of {sent}, {fidelity:.1} dB");
    }
    alice_call.hang_up().await;
    bob_call.ended().await;
    println!("files: {}", folder.display());
}
