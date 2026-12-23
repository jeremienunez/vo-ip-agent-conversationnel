use std::fmt;

use tokio::sync::mpsc;

use crate::message::{SipUri, StatusCode};

/// Identifier of one leg of a call, unique in the process.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LegId(pub(super) String);

impl LegId {
    /// Identifier for a leg that does not come from this stack, in tests.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

impl fmt::Display for LegId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Something the other party of a leg did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegEvent {
    /// Their phone rings.
    Ringing,
    /// They answered our call.
    Answered { sdp: Option<String> },
    /// They want to change the media, typically to put us on hold. Must be
    /// answered with [`super::CallLeg::answer_offer`]. Without description,
    /// they expect an offer from us.
    Offer { sdp: Option<String> },
    /// Their answer to an offer we made while accepting something.
    AnswerReceived { sdp: String },
    /// They want us to call someone else in their place.
    TransferRequested { target: SipUri },
    /// How the transfer we asked for is going.
    TransferProgress { status: StatusCode, finished: bool },
    /// A message during the call, often a key pressed.
    Info { content_type: String, body: Vec<u8> },
    /// The leg is over. `status` is set when it was never answered. Otherwise,
    /// `reason` tells what the other party did: "hung up".
    Ended {
        status: Option<StatusCode>,
        reason: String,
    },
}

/// Where the events of a leg are sent.
pub type LegEvents = mpsc::UnboundedSender<(LegId, LegEvent)>;

/// Keeps the events until someone listens, so that none is lost between the
/// arrival of a call and its handling.
pub(super) enum Listener {
    Nobody(Vec<LegEvent>),
    Attached(LegEvents),
}

impl Listener {
    pub fn notify(&mut self, leg: &LegId, event: LegEvent) {
        match self {
            Self::Nobody(events) => events.push(event),
            Self::Attached(listener) => {
                let _ = listener.send((leg.clone(), event));
            }
        }
    }

    /// Send the events to `listener` from now on, starting with those that
    /// nobody received.
    pub fn attach(&mut self, leg: &LegId, listener: LegEvents) {
        if let Self::Nobody(events) = self {
            for event in events.drain(..) {
                let _ = listener.send((leg.clone(), event));
            }
        }
        *self = Self::Attached(listener);
    }
}
