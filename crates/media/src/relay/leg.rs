use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::forward::{self, Channel};
use super::ports::Sockets;
use super::route::Route;
use crate::negotiation::{Agreement, Encryption, Negotiation, NegotiationError, Proposal};
use crate::rtp::StreamQuality;

/// Audio of one phone in a call: what was agreed with it, and its sockets.
/// They close when this is dropped.
pub struct MediaLeg {
    negotiation: Mutex<Negotiation>,
    channel: Arc<Channel>,
    address: SocketAddr,
    _stop: DropGuard,
}

/// What was measured on the audio of one phone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LegReport {
    /// Quality of what the phone sent.
    pub received: StreamQuality,
    pub packets_sent: u64,
}

impl MediaLeg {
    pub(super) fn start(
        sockets: Sockets,
        address: SocketAddr,
        signalling_ip: IpAddr,
        encryption: Encryption,
    ) -> Self {
        let channel = Arc::new(Channel::new(sockets, signalling_ip));
        let stop = CancellationToken::new();
        tokio::spawn(forward::run(Arc::clone(&channel), stop.clone()));
        Self {
            negotiation: Mutex::new(Negotiation::new(address, encryption)),
            channel,
            address,
            _stop: stop.drop_guard(),
        }
    }

    /// Address where the phone sends its audio.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Write an offer for this phone.
    pub fn offer(&self, wanted: &Proposal) -> String {
        self.negotiation.lock().offer(wanted)
    }

    /// Take the answer of this phone to our offer.
    pub fn receive_answer(&self, sdp: &str) -> Result<(), NegotiationError> {
        let mut negotiation = self.negotiation.lock();
        let agreement = negotiation.receive_answer(sdp)?;
        self.channel.install(agreement);
        Ok(())
    }

    /// Take an offer of this phone, to be answered with [`Self::answer`].
    pub fn receive_offer(&self, sdp: &str) -> Result<Proposal, NegotiationError> {
        self.negotiation.lock().receive_offer(sdp)
    }

    /// Answer the offer of this phone, so that it can talk with `other`.
    pub fn answer(&self, other: &Self) -> Result<String, NegotiationError> {
        let agreed = other.agreement().ok_or(NegotiationError::Unexpected)?;
        let mut negotiation = self.negotiation.lock();
        let answer = negotiation.answer(&agreed)?;
        if let Some(agreement) = negotiation.agreement() {
            self.channel.install(agreement);
        }
        Ok(answer)
    }

    pub fn agreement(&self) -> Option<Agreement> {
        self.negotiation.lock().agreement().cloned()
    }

    /// Send to each phone what the other says. To be called again after each
    /// change of what was agreed with either.
    pub fn connect(first: &Self, second: &Self) {
        let (Some(first_agreement), Some(second_agreement)) =
            (first.agreement(), second.agreement())
        else {
            return;
        };
        let there = Route::between(&first_agreement, &second_agreement);
        let back = Route::between(&second_agreement, &first_agreement);
        first.channel.connect(&second.channel, there);
        second.channel.connect(&first.channel, back);
    }

    /// Whether two phones, which agreed separately with us, can talk without
    /// negotiating again.
    pub fn can_talk(first: &Self, second: &Self) -> bool {
        match (first.agreement(), second.agreement()) {
            (Some(first), Some(second)) => {
                Route::carries_voice(&first, &second) && Route::carries_voice(&second, &first)
            }
            _ => false,
        }
    }

    pub fn report(&self) -> LegReport {
        self.channel.report()
    }

    /// How long ago the phone sent its last packet, or was asked to.
    pub fn idle_for(&self) -> Duration {
        self.channel.last_packet().map_or(Duration::ZERO, |last| {
            Instant::now().saturating_duration_since(last)
        })
    }
}
