use async_trait::async_trait;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use voip_core::domain::{Address, HomeDomain, Phone};
use voip_core::ports::{DialogName, LineError, LineEvent, LineEvents, LineId, PhoneLines};
use voip_sip::endpoint::{LegError, OutgoingCall};
use voip_sip::{CallLeg, Endpoint, LegEvent, LegEvents, LegId, SipUri, StatusCode};

use super::address::{name_addr, peer_of, replaced_dialog, subscriber};

/// The lines between this server and the phones: each one is a leg of a call.
pub struct SipLines {
    endpoint: Endpoint,
    home: HomeDomain,
}

impl SipLines {
    pub fn new(endpoint: Endpoint, home: HomeDomain) -> Self {
        Self { endpoint, home }
    }

    fn leg(&self, line: &LineId) -> Option<CallLeg> {
        self.endpoint.leg(&LegId::new(line.0.as_str()))
    }

    fn talking(&self, line: &LineId) -> Result<CallLeg, LineError> {
        self.leg(line)
            .ok_or_else(|| LineError("the line is over".into()))
    }
}

#[async_trait]
impl PhoneLines for SipLines {
    fn ring(&self, phone: &Phone, from: &Address, sdp: String, events: LineEvents) -> LineId {
        let to = name_addr(&self.home.address_of(&phone.user));
        let uri = SipUri::parse(&phone.contact.uri).unwrap_or_else(|_| to.uri.clone());
        let call = OutgoingCall {
            uri,
            peer: peer_of(&phone.contact),
            from: name_addr(from),
            to,
            sdp,
            login: None,
        };
        let leg = self.endpoint.call(call, translate(&self.endpoint, events));
        LineId(leg.id().to_string())
    }

    fn listen(&self, line: &LineId, events: LineEvents) {
        if let Some(leg) = self.leg(line) {
            leg.listen(translate(&self.endpoint, events));
        } else {
            // It ended before anyone listened.
            let ended = LineEvent::Ended {
                status: None,
                reason: "hung up".into(),
            };
            let _ = events.send((line.clone(), ended));
        }
    }

    async fn show_ringing(&self, line: &LineId) {
        if let Some(leg) = self.leg(line) {
            let _ = leg.ring().await;
        }
    }

    async fn answer(&self, line: &LineId, sdp: &str) -> Result<(), LineError> {
        self.talking(line)?.accept(sdp).await.map_err(line_error)
    }

    async fn refuse(&self, line: &LineId, status: u16) {
        if let Some(leg) = self.leg(line) {
            leg.reject(StatusCode(status)).await;
        }
    }

    async fn hang_up(&self, line: &LineId) {
        if let Some(leg) = self.leg(line) {
            leg.hang_up().await;
        }
    }

    async fn offer_media(&self, line: &LineId, sdp: &str) -> Result<Option<String>, LineError> {
        let (leg, sdp) = (self.talking(line)?, sdp.to_string());
        // In its own task: once sent, an offer must be followed to its end,
        // even if the caller of this function does not wait.
        tokio::spawn(async move { leg.offer(&sdp).await })
            .await
            .map_err(|error| LineError(error.to_string()))?
            .map_err(line_error)
    }

    async fn answer_media(&self, line: &LineId, answer: Result<String, u16>) {
        if let Some(leg) = self.leg(line) {
            leg.answer_offer(answer.map_err(StatusCode)).await;
        }
    }

    async fn report_transfer(&self, line: &LineId, status: u16) {
        if let Some(leg) = self.leg(line) {
            if let Err(error) = leg.report_transfer(StatusCode(status)).await {
                debug!(%error, status, "progress of the transfer not reported");
            }
        }
    }

    async fn send_info(&self, line: &LineId, content_type: &str, body: Vec<u8>) {
        if let Some(leg) = self.leg(line) {
            if let Err(error) = leg.send_info(content_type, body).await {
                debug!(%error, "message not passed on");
            }
        }
    }

    fn find(&self, name: &DialogName) -> Option<LineId> {
        self.endpoint
            .find_dialog(&name.call_id, &name.service_tag, &name.phone_tag)
            .map(|leg| LineId(leg.to_string()))
    }
}

fn line_error(error: LegError) -> LineError {
    LineError(error.to_string())
}

/// Listener of a leg that passes its events on, in the words of the service.
fn translate(endpoint: &Endpoint, events: LineEvents) -> LegEvents {
    let (listener, mut received) = mpsc::unbounded_channel::<(LegId, LegEvent)>();
    let endpoint = endpoint.clone();
    // Ends when the leg does, or when someone else listens to it.
    tokio::spawn(async move {
        while let Some((leg, event)) = received.recv().await {
            if let LegEvent::TransferRequested { target } = &event {
                if subscriber(target).is_none() {
                    refuse_transfer(&endpoint, &leg).await;
                    continue;
                }
            }
            if let Some(event) = line_event(event) {
                let _ = events.send((LineId(leg.to_string()), event));
            }
        }
    });
    listener
}

/// The same event for the service, if it matters there.
fn line_event(event: LegEvent) -> Option<LineEvent> {
    Some(match event {
        LegEvent::Ringing => LineEvent::Ringing,
        LegEvent::Answered { sdp } => LineEvent::Answered { sdp },
        LegEvent::Offer { sdp } => LineEvent::MediaOffered { sdp },
        LegEvent::AnswerReceived { sdp } => LineEvent::MediaAnswered { sdp },
        LegEvent::TransferRequested { target } => LineEvent::TransferRequested {
            replaces: replaced_dialog(&target),
            target: subscriber(&target)?,
        },
        LegEvent::Info { content_type, body } => LineEvent::Info { content_type, body },
        LegEvent::Ended { status, reason } => LineEvent::Ended {
            status: status.map(|status| status.0),
            reason,
        },
        // This server never asks a phone for a transfer.
        LegEvent::TransferProgress { .. } => return None,
    })
}

/// The target is not someone.
async fn refuse_transfer(endpoint: &Endpoint, leg: &LegId) {
    warn!(%leg, "transfer to an unusable address refused");
    if let Some(leg) = endpoint.leg(leg) {
        let _ = leg.report_transfer(StatusCode::NOT_FOUND).await;
    }
}
