//! Session descriptions (RFC 8866): what a phone can play, and where.
//!
//! | File     | Role                                       |
//! |----------|--------------------------------------------|
//! | `parser` | Read a description                         |
//! | `writer` | Write an offer or an answer                |
//! | `codec`  | A codec, as it is described                |
//! | `crypto` | The keys of an encrypted stream (RFC 4568) |

mod codec;
mod crypto;
mod parser;
mod writer;

use std::net::IpAddr;

pub use codec::Codec;
pub use crypto::CryptoLine;
pub use parser::{parse, SdpError};
pub use writer::{Answer, Offer, Origin};

/// Which way the audio flows, seen from the phone that wrote the description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Direction {
    pub sends: bool,
    pub receives: bool,
}

impl Direction {
    pub const BOTH: Self = Self::new(true, true);

    pub const fn new(sends: bool, receives: bool) -> Self {
        Self { sends, receives }
    }

    /// Name of the attribute.
    pub const fn as_str(self) -> &'static str {
        match (self.sends, self.receives) {
            (true, true) => "sendrecv",
            (true, false) => "sendonly",
            (false, true) => "recvonly",
            (false, false) => "inactive",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [(true, true), (true, false), (false, true), (false, false)]
            .into_iter()
            .map(|(sends, receives)| Self::new(sends, receives))
            .find(|direction| direction.as_str() == name)
    }
}

/// One `m=` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// `audio`, `video`...
    pub kind: String,
    /// Zero when the phone does not want this media.
    pub port: u16,
    /// `RTP/AVP`, or `RTP/SAVP` when it is encrypted.
    pub protocol: String,
    /// Payload types as they were written.
    pub formats: Vec<String>,
    pub address: Option<IpAddr>,
    /// Port of the RTCP reports, when it is not the next one.
    pub rtcp_port: Option<u16>,
    pub direction: Direction,
    /// Milliseconds of audio in each packet.
    pub packet_time: Option<u16>,
    /// The formats whose codec is known, in order of preference.
    pub codecs: Vec<Codec>,
    pub crypto: Vec<CryptoLine>,
}

impl Media {
    /// Whether the phone expects encrypted packets.
    pub fn is_encrypted(&self) -> bool {
        self.protocol.starts_with("RTP/SAVP")
    }

    /// Whether this stack can handle the section.
    pub fn is_usable_audio(&self) -> bool {
        self.kind == "audio"
            && self.port != 0
            && matches!(
                self.protocol.as_str(),
                "RTP/AVP" | "RTP/SAVP" | "RTP/AVPF" | "RTP/SAVPF"
            )
    }
}

/// Description received from a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDescription {
    pub media: Vec<Media>,
}

impl SessionDescription {
    /// The audio section to use, with its position.
    pub fn audio(&self) -> Option<(usize, &Media)> {
        self.media
            .iter()
            .enumerate()
            .find(|(_, media)| media.is_usable_audio())
    }
}
