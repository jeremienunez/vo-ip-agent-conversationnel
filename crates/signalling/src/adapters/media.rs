//! Carries the audio with the relay of `voip-media`.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dashmap::DashMap;
use parking_lot::Mutex;
use uuid::Uuid;

use voip_core::domain::LineQuality;
use voip_core::ports::{MediaError, MediaGateway, MediaId, MediaOffer};
use voip_media::negotiation::{Agreement, Encryption, Proposal};
use voip_media::{MediaLeg, MediaRelay};

use crate::config::MediaEncryption;

/// The relay, and the audio of each phone in a call.
pub struct RelayGateway {
    relay: MediaRelay,
    encryption: MediaEncryption,
    phones: DashMap<MediaId, Arc<PhoneAudio>>,
}

struct PhoneAudio {
    leg: MediaLeg,
    /// What the phone is asking for, until it is answered.
    wanted: Mutex<Option<Proposal>>,
}

impl RelayGateway {
    pub fn new(relay: MediaRelay, encryption: MediaEncryption) -> Self {
        Self {
            relay,
            encryption,
            phones: DashMap::new(),
        }
    }

    fn phone(&self, id: MediaId) -> Result<Arc<PhoneAudio>, MediaError> {
        // The guard of the map must not be kept while the relay works.
        let phone = self.phones.get(&id).map(|phone| Arc::clone(&phone));
        phone.ok_or_else(|| MediaError("the audio is closed".into()))
    }
}

#[async_trait]
impl MediaGateway for RelayGateway {
    async fn open(&self, phone_ip: IpAddr, private: bool) -> Result<MediaId, MediaError> {
        let encryption = match self.encryption {
            MediaEncryption::Required => Encryption::Required,
            // The keys travel in the SIP messages: offering them on a line
            // that anyone can read would protect nothing.
            MediaEncryption::Auto if private => Encryption::Offered,
            MediaEncryption::Auto | MediaEncryption::OnRequest => Encryption::OnRequest,
        };
        let leg = self
            .relay
            .open(phone_ip, encryption)
            .await
            .map_err(|error| MediaError(format!("no audio port available: {error}")))?;
        let id = MediaId(Uuid::new_v4());
        let phone = PhoneAudio {
            leg,
            wanted: Mutex::new(None),
        };
        self.phones.insert(id, Arc::new(phone));
        Ok(id)
    }

    fn close(&self, id: MediaId) {
        self.phones.remove(&id);
    }

    fn receive_offer(&self, id: MediaId, sdp: &str) -> Result<MediaOffer, MediaError> {
        let phone = self.phone(id)?;
        let wanted = phone.leg.receive_offer(sdp).map_err(refused)?;
        let offer = MediaOffer {
            holds: wanted.is_hold(),
            changes: phone
                .leg
                .agreement()
                .is_none_or(|agreement| differs(&wanted, &agreement)),
        };
        *phone.wanted.lock() = Some(wanted);
        Ok(offer)
    }

    fn answer(&self, id: MediaId, other: MediaId) -> Result<String, MediaError> {
        let (phone, other) = (self.phone(id)?, self.phone(other)?);
        phone.wanted.lock().take();
        phone.leg.answer(&other.leg).map_err(refused)
    }

    fn offer(&self, id: MediaId, other: Option<MediaId>) -> Result<String, MediaError> {
        let proposal = match other {
            None => Proposal::universal(),
            Some(other) => {
                let other = self.phone(other)?;
                let wanted = other.wanted.lock().clone();
                wanted.unwrap_or_else(|| match other.leg.agreement() {
                    Some(agreement) => Proposal {
                        codecs: agreement.sent,
                        packet_time: agreement.packet_time,
                        ..Proposal::universal()
                    },
                    None => Proposal::universal(),
                })
            }
        };
        Ok(self.phone(id)?.leg.offer(&proposal))
    }

    fn receive_answer(&self, id: MediaId, sdp: &str) -> Result<(), MediaError> {
        self.phone(id)?.leg.receive_answer(sdp).map_err(refused)
    }

    fn can_talk(&self, first: MediaId, second: MediaId) -> bool {
        match (self.phone(first), self.phone(second)) {
            (Ok(first), Ok(second)) => MediaLeg::can_talk(&first.leg, &second.leg),
            _ => false,
        }
    }

    fn connect(&self, first: MediaId, second: MediaId) {
        if let (Ok(first), Ok(second)) = (self.phone(first), self.phone(second)) {
            MediaLeg::connect(&first.leg, &second.leg);
        }
    }

    fn codec(&self, id: MediaId) -> Option<String> {
        let agreement = self.phone(id).ok()?.leg.agreement()?;
        agreement.voice().map(|codec| codec.name.clone())
    }

    fn quality(&self, id: MediaId) -> LineQuality {
        let Ok(phone) = self.phone(id) else {
            return LineQuality::default();
        };
        let report = phone.leg.report();
        LineQuality {
            packets_received: report.received.packets_received,
            packets_sent: report.packets_sent,
            packet_loss_percent: report.received.loss_percent(),
            jitter_ms: report.received.jitter_ms,
            mos: report.received.mos(),
        }
    }

    fn idle_for(&self, id: MediaId) -> Duration {
        self.phone(id)
            .map_or(Duration::ZERO, |phone| phone.leg.idle_for())
    }
}

/// Whether the audio must change to give the phone what it wants. Phones also
/// repeat what was agreed, only to show that they are still there.
fn differs(wanted: &Proposal, agreement: &Agreement) -> bool {
    let still_offered = agreement
        .voice()
        .is_some_and(|voice| wanted.codecs.iter().any(|codec| codec.is_same(voice)));
    wanted.direction != agreement.direction || !still_offered
}

fn refused(error: impl std::fmt::Display) -> MediaError {
    MediaError(error.to_string())
}
