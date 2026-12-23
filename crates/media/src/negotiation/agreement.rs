use std::net::SocketAddr;

use super::NegotiationError;
use crate::sdp::{Codec, Direction, Media};
use crate::srtp::{KeyMaterial, Suite};

/// Keys exchanged with a phone.
#[derive(Clone, PartialEq, Eq)]
pub struct AgreedEncryption {
    pub(super) tag: u32,
    pub suite: Suite,
    pub ours: KeyMaterial,
    pub theirs: KeyMaterial,
}

/// What was agreed with one phone.
#[derive(Clone, PartialEq, Eq)]
pub struct Agreement {
    /// Codecs of the packets the phone sends, with the numbers it uses.
    pub received: Vec<Codec>,
    /// Codecs of the packets it accepts, with the numbers it expects. The
    /// first is the one it prefers.
    pub sent: Vec<Codec>,
    /// What the phone does: sends, receives, or both.
    pub direction: Direction,
    pub packet_time: Option<u16>,
    /// Where the phone wants the audio.
    pub audio_address: SocketAddr,
    /// Where it wants the reports.
    pub report_address: SocketAddr,
    pub encryption: Option<AgreedEncryption>,
}

impl Agreement {
    pub(super) fn new(
        audio: &Media,
        received: Vec<Codec>,
        sent: Vec<Codec>,
        direction: Direction,
        encryption: Option<AgreedEncryption>,
    ) -> Result<Self, NegotiationError> {
        // A host name instead of an address: nothing could be sent there.
        let address = audio.address.ok_or(NegotiationError::NoAudio)?;
        let report_port = audio.rtcp_port.unwrap_or(audio.port.saturating_add(1));
        Ok(Self {
            received,
            sent,
            direction,
            packet_time: audio.packet_time,
            audio_address: SocketAddr::new(address, audio.port),
            report_address: SocketAddr::new(address, report_port),
            encryption,
        })
    }

    /// Codec of the voice.
    pub fn voice(&self) -> Option<&Codec> {
        self.sent.iter().find(|codec| codec.is_voice())
    }
}
