//! A complete signalling service and softphones, on the loopback interface.
//! Shared by the integration tests of the signalling service and of the API.
//!
//! | File          | Role                                                    |
//! |---------------|---------------------------------------------------------|
//! | `platform`    | The service, started for one test                       |
//! | `server`      | The same, as a program of its own, to measure it        |
//! | `phone`       | A softphone: registers, calls, answers                  |
//! | `call`        | A call, seen by one phone: hold, transfer, keys         |
//! | `audio`       | What the phone sends and hears, encrypted or not        |
//! | `tone`        | Tones, recognisable once received                       |
//! | `voice`       | Recorded voices, compared with what was heard           |
//! | `program`     | One of our programs, run as in production              |
//! | `raw`         | Requests written by hand                                |
//! | `damage`      | Damaged messages, to see what they break                |
//! | `certificate` | Certificate of the service, for the calls over TLS      |

mod audio;
mod call;
mod certificate;
pub mod damage;
mod phone;
mod platform;
mod program;
pub mod raw;
mod server;
mod tone;
mod voice;

use std::future::Future;
use std::time::Duration;

pub use audio::time_exchange;
pub use call::PhoneCall;
pub use certificate::Certificate;
pub use phone::{Phone, PhoneSettings};
pub use platform::{accounts, conversation, free_port, Platform, DOMAIN};
pub use program::{free_address, isolated, Program, Usage};
pub use server::Server;
pub use tone::{assert_they_talk, energy_at, exchange_tones};
pub use voice::{assert_clear, exchange_voices, exchange_with_echo, fidelity, save, Voice};
pub use voip_media::sdp::Codec;
pub use voip_sip::{LegEvent, Peer, Protocol};

/// Wait for something that must happen by itself.
pub async fn soon<F: Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .unwrap_or_else(|_| panic!("{what}: nothing happened in time"))
}
