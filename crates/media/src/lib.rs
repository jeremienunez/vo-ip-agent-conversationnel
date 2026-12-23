//! Media stack of the platform, written for it and without any telephony
//! library. Only the AES and SHA-1 primitives come from elsewhere.
//!
//! | Folder        | Role                                                      |
//! |---------------|-----------------------------------------------------------|
//! | `sdp`         | Read and write the session descriptions (RFC 8866)        |
//! | `negotiation` | Agree with a phone on codecs, direction and encryption    |
//! | `codec`       | G.711, the codec that every phone speaks                  |
//! | `rtp`         | Audio packets and the quality of a stream (RFC 3550)      |
//! | `srtp`        | Encryption of the packets (RFC 3711)                      |
//! | `relay`       | Sockets, and the forwarding of packets between two phones |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod codec;
pub mod negotiation;
pub mod relay;
pub mod rtp;
pub mod sdp;
pub mod srtp;

pub use negotiation::NegotiationError;
pub use relay::{Encryption, MediaLeg, MediaRelay, RelayConfig};
pub use rtp::StreamQuality;
