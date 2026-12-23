//! A complete signalling service and softphones, on the loopback interface.
//! Shared by the integration tests of the signalling service and of the API.
//!
//! | File          | Role                                                    |
//! |---------------|---------------------------------------------------------|
//! | `platform`    | The service, started for one test                       |
//! | `phone`       | A softphone: registers, calls, answers                  |
//! | `call`        | A call, seen by one phone: hold, transfer, keys         |
//! | `audio`       | What the phone sends and hears, encrypted or not        |
//! | `tone`        | Tones, recognisable once received                       |
//! | `program`     | One of our programs, run as in production              |
//! | `raw`         | REGISTER requests written by hand                       |
//! | `certificate` | Certificate of the service, for the calls over TLS      |

// A test that cannot go on must stop where it is.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod audio;
mod call;
mod certificate;
mod phone;
mod platform;
mod program;
pub mod raw;
mod tone;

use std::future::Future;
use std::time::Duration;

pub use call::PhoneCall;
pub use certificate::Certificate;
pub use phone::{Phone, PhoneSettings};
pub use platform::{free_port, Platform, DOMAIN};
pub use program::{free_address, isolated, Program};
pub use tone::{assert_they_talk, energy_at, exchange_tones};
pub use voip_media::sdp::Codec;
pub use voip_sip::{LegEvent, Protocol};

/// Wait for something that must happen by itself.
pub async fn soon<F: Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .unwrap_or_else(|_| panic!("{what}: nothing happened in time"))
}
