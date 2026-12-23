use std::net::IpAddr;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

use crate::domain::LineQuality;

/// Identifies the audio of one phone in a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaId(pub Uuid);

/// No audio is possible.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct MediaError(pub String);

/// What a phone asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaOffer {
    /// It does not want to hear the other party any more.
    pub holds: bool,
    /// It differs from what was agreed before.
    pub changes: bool,
}

/// Carries the audio between the phones.
#[async_trait]
pub trait MediaGateway: Send + Sync {
    /// Prepare the audio of a phone whose messages come from `phone_ip`.
    /// `private` tells that nobody can read these messages on the way.
    async fn open(&self, phone_ip: IpAddr, private: bool) -> Result<MediaId, MediaError>;

    /// Forget the audio of a phone.
    fn close(&self, id: MediaId);

    /// Take the session description offered by a phone.
    fn receive_offer(&self, id: MediaId, sdp: &str) -> Result<MediaOffer, MediaError>;

    /// Answer the offer of a phone, so that it can talk with `other`.
    fn answer(&self, id: MediaId, other: MediaId) -> Result<String, MediaError>;

    /// Write an offer that suits `other`, or anybody.
    fn offer(&self, id: MediaId, other: Option<MediaId>) -> Result<String, MediaError>;

    /// Take the answer of a phone to our offer.
    fn receive_answer(&self, id: MediaId, sdp: &str) -> Result<(), MediaError>;

    /// Whether two phones can talk with what they agreed separately.
    fn can_talk(&self, first: MediaId, second: MediaId) -> bool;

    /// Send to each phone what the other says. To be called again after each
    /// change.
    fn connect(&self, first: MediaId, second: MediaId);

    /// Name of the codec used by a phone.
    fn codec(&self, id: MediaId) -> Option<String>;

    fn quality(&self, id: MediaId) -> LineQuality;

    /// How long ago the phone was last heard.
    fn idle_for(&self, id: MediaId) -> Duration;
}
