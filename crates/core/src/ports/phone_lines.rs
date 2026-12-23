use std::fmt;

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::mpsc;

use crate::domain::{Address, Phone};

/// Identifies the line between the service and one phone, for one call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LineId(pub String);

impl fmt::Display for LineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a phone designates one of its own lines, to be replaced by a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogName {
    pub call_id: String,
    /// Tag of the service in this dialog.
    pub service_tag: String,
    /// Tag of the phone.
    pub phone_tag: String,
}

/// What happens on a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineEvent {
    Ringing,
    /// The phone was answered, with its session description.
    Answered {
        sdp: Option<String>,
    },
    /// The phone wants to change the audio, typically to hold the call. To be
    /// answered with [`PhoneLines::answer_media`]. Without description, the
    /// phone expects a proposal.
    MediaOffered {
        sdp: Option<String>,
    },
    /// Answer to a proposal we made by accepting something.
    MediaAnswered {
        sdp: String,
    },
    /// The phone sends its correspondent to someone else.
    TransferRequested {
        target: Address,
        /// Line of the same phone with the target, when they already talked.
        replaces: Option<DialogName>,
    },
    /// A message for the other party, often a key pressed.
    Info {
        content_type: String,
        body: Vec<u8>,
    },
    /// The line is over. `status` is set when it was never answered. Otherwise,
    /// `reason` tells what the phone did: "hung up".
    Ended {
        status: Option<u16>,
        reason: String,
    },
}

/// Where the events of a line are sent.
pub type LineEvents = mpsc::UnboundedSender<(LineId, LineEvent)>;

/// Why something could not be done on a line.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct LineError(pub String);

/// Talks to the phones.
#[async_trait]
pub trait PhoneLines: Send + Sync {
    /// Make a phone ring, on behalf of `from`.
    fn ring(&self, phone: &Phone, from: &Address, sdp: String, events: LineEvents) -> LineId;

    /// Send the events of a line to `events` from now on.
    fn listen(&self, line: &LineId, events: LineEvents);

    /// Tell a caller that the phone of the callee rings.
    async fn show_ringing(&self, line: &LineId);

    /// Answer a caller.
    async fn answer(&self, line: &LineId, sdp: &str) -> Result<(), LineError>;

    /// Refuse a caller.
    async fn refuse(&self, line: &LineId, status: u16);

    /// End a line, whatever its state.
    async fn hang_up(&self, line: &LineId);

    /// Propose other settings to a phone during the call, and return its
    /// answer.
    async fn offer_media(&self, line: &LineId, sdp: &str) -> Result<Option<String>, LineError>;

    /// Answer a [`LineEvent::MediaOffered`]. The error is a SIP status.
    async fn answer_media(&self, line: &LineId, answer: Result<String, u16>);

    /// Tell a phone how the transfer it asked for is going, as a SIP status.
    async fn report_transfer(&self, line: &LineId, status: u16);

    /// Pass a message on.
    async fn send_info(&self, line: &LineId, content_type: &str, body: Vec<u8>);

    /// Find a line by the name its phone gives it.
    fn find(&self, name: &DialogName) -> Option<LineId>;
}
