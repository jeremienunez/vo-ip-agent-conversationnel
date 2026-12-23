//! Agreement with one phone on the audio of a call (RFC 3264): one side
//! offers, the other answers.
//!
//! The server stands between two phones and wants them to agree with each
//! other: what one offers is proposed to the other, whose answer decides what
//! is answered to the first.
//!
//! | File        | Role                             |
//! |-------------|----------------------------------|
//! | `agreement` | What was agreed with a phone     |
//! | `codecs`    | Which codecs both phones can use |

mod agreement;
mod codecs;

use std::net::SocketAddr;

use thiserror::Error;

use crate::sdp::{
    self, Answer, Codec, CryptoLine, Direction, Media, Offer, Origin, SdpError, SessionDescription,
};
use crate::srtp::{KeyMaterial, Suite};

pub use agreement::{AgreedEncryption, Agreement};
use codecs::{accepted_by_both, with_g711};

/// Whether the audio exchanged with a phone is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// Only when the phone asks for it.
    OnRequest,
    /// Always offered to the phone, and accepted without if it calls so.
    Offered,
    /// A phone that does not encrypt is refused.
    Required,
}

/// Why no agreement was found. The call cannot take place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NegotiationError {
    #[error(transparent)]
    Invalid(#[from] SdpError),
    #[error("no audio that this server can relay")]
    NoAudio,
    #[error("no codec in common")]
    NoCommonCodec,
    #[error("encrypted audio is required")]
    EncryptionRequired,
    #[error("the encryption of the phone is not supported")]
    EncryptionUnsupported,
    #[error("nothing was being negotiated")]
    Unexpected,
}

/// The audio a phone wants, to be proposed to another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// In order of preference.
    pub codecs: Vec<Codec>,
    pub direction: Direction,
    pub packet_time: Option<u16>,
}

impl Proposal {
    /// What every phone accepts. Used when there is no offer to relay.
    pub fn universal() -> Self {
        Self {
            codecs: vec![Codec::pcma(), Codec::pcmu(), Codec::telephone_event(101)],
            direction: Direction::BOTH,
            packet_time: None,
        }
    }

    /// Whether the phone puts the other party on hold.
    pub fn is_hold(&self) -> bool {
        !self.direction.receives
    }
}

enum Pending {
    /// We offered this, and wait for the answer.
    Sent(Proposal),
    /// The phone offered this, and waits for our answer. The number is the
    /// position of the audio section.
    Received(SessionDescription, usize),
}

/// State of the negotiation with one phone.
pub struct Negotiation {
    origin: Origin,
    encryption: Encryption,
    /// Our key for each suite, kept for the whole call: changing it would cut
    /// the audio for an instant.
    keys: [CryptoLine; 2],
    pending: Option<Pending>,
    agreement: Option<Agreement>,
}

impl Negotiation {
    /// `address` is where the phone can send its audio.
    pub fn new(address: SocketAddr, encryption: Encryption) -> Self {
        let line = |tag, suite| CryptoLine {
            tag,
            suite,
            key: KeyMaterial::random(),
        };
        Self {
            origin: Origin {
                session: u64::from(rand::random::<u32>()),
                version: 0,
                address,
            },
            encryption,
            keys: [line(1, Suite::ALL[0]), line(2, Suite::ALL[1])],
            pending: None,
            agreement: None,
        }
    }

    /// What was agreed last.
    pub fn agreement(&self) -> Option<&Agreement> {
        self.agreement.as_ref()
    }

    /// Offer to this phone what another one wants. G.711 is added, because the
    /// server can convert it.
    pub fn offer(&mut self, wanted: &Proposal) -> String {
        let proposal = Proposal {
            codecs: with_g711(&wanted.codecs),
            ..wanted.clone()
        };
        self.origin.version += 1;
        let encrypted = match &self.agreement {
            // The phone already chose.
            Some(agreement) => agreement.encryption.is_some(),
            None => self.encryption != Encryption::OnRequest,
        };
        let text = Offer {
            origin: self.origin,
            codecs: &proposal.codecs,
            direction: proposal.direction,
            packet_time: proposal.packet_time,
            crypto: if encrypted { &self.keys } else { &[] },
        }
        .to_string();
        self.pending = Some(Pending::Sent(proposal));
        text
    }

    /// Conclude with the answer of the phone to our offer.
    pub fn receive_answer(&mut self, text: &str) -> Result<&Agreement, NegotiationError> {
        let Some(Pending::Sent(proposal)) = self.pending.take() else {
            return Err(NegotiationError::Unexpected);
        };
        let description = sdp::parse(text)?;
        let (_, audio) = description.audio().ok_or(NegotiationError::NoAudio)?;
        let encryption = self.encryption_with(audio)?;
        // A phone may number the codecs differently in its answer.
        let received: Vec<Codec> = audio
            .codecs
            .iter()
            .filter_map(|theirs| proposal.codecs.iter().find(|ours| ours.is_same(theirs)))
            .cloned()
            .collect();
        if !received.iter().any(Codec::is_voice) {
            return Err(NegotiationError::NoCommonCodec);
        }
        let sent = audio
            .codecs
            .iter()
            .filter(|theirs| proposal.codecs.iter().any(|ours| ours.is_same(theirs)))
            .cloned()
            .collect();
        let direction = Direction {
            sends: audio.direction.sends && proposal.direction.receives,
            receives: audio.direction.receives && proposal.direction.sends,
        };
        let agreement = Agreement::new(audio, received, sent, direction, encryption)?;
        Ok(self.agreement.insert(agreement))
    }

    /// Take the offer of the phone. It is only accepted by [`Self::answer`].
    pub fn receive_offer(&mut self, text: &str) -> Result<Proposal, NegotiationError> {
        let description = sdp::parse(text)?;
        let (index, audio) = description.audio().ok_or(NegotiationError::NoAudio)?;
        self.encryption_with(audio)?;
        if !audio.codecs.iter().any(Codec::is_voice) {
            return Err(NegotiationError::NoCommonCodec);
        }
        let proposal = Proposal {
            codecs: audio.codecs.clone(),
            direction: audio.direction,
            packet_time: audio.packet_time,
        };
        self.pending = Some(Pending::Received(description, index));
        Ok(proposal)
    }

    /// Accept the offer of the phone, within the limits of what was agreed
    /// with the `other` one.
    pub fn answer(&mut self, other: &Agreement) -> Result<String, NegotiationError> {
        let Some(Pending::Received(offer, accepted)) = self.pending.take() else {
            return Err(NegotiationError::Unexpected);
        };
        let audio = &offer.media[accepted];
        let encryption = self.encryption_with(audio)?;
        let codecs =
            accepted_by_both(&audio.codecs, &other.sent).ok_or(NegotiationError::NoCommonCodec)?;
        let direction = Direction {
            sends: audio.direction.sends && other.direction.receives,
            receives: audio.direction.receives && other.direction.sends,
        };
        self.origin.version += 1;
        let crypto = encryption.as_ref().map(|encryption| CryptoLine {
            tag: encryption.tag,
            suite: encryption.suite,
            key: encryption.ours.clone(),
        });
        let text = Answer {
            origin: self.origin,
            offer: &offer,
            accepted,
            codecs: &codecs,
            // Same flow, seen from our side.
            direction: Direction::new(direction.receives, direction.sends),
            packet_time: other.packet_time.or(audio.packet_time),
            crypto: crypto.as_ref(),
        }
        .to_string();
        let agreement = Agreement::new(audio, codecs.clone(), codecs, direction, encryption)?;
        self.agreement = Some(agreement);
        Ok(text)
    }

    /// Keys to use with a phone that sent this section. `None` when it does
    /// not encrypt.
    fn encryption_with(&self, audio: &Media) -> Result<Option<AgreedEncryption>, NegotiationError> {
        if !audio.is_encrypted() {
            return match self.encryption {
                Encryption::Required => Err(NegotiationError::EncryptionRequired),
                _ => Ok(None),
            };
        }
        let theirs = audio
            .crypto
            .first()
            .ok_or(NegotiationError::EncryptionUnsupported)?;
        let ours = self
            .keys
            .iter()
            .find(|line| line.suite == theirs.suite)
            .ok_or(NegotiationError::EncryptionUnsupported)?;
        Ok(Some(AgreedEncryption {
            tag: theirs.tag,
            suite: theirs.suite,
            ours: ours.key.clone(),
            theirs: theirs.key.clone(),
        }))
    }
}

#[cfg(test)]
mod tests;
