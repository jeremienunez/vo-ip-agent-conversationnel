use tokio::time::{sleep_until, Instant};
use tracing::{debug, warn};

use super::party::{Audio, Party};
use super::service::{CallService, CallTask, Order};
use crate::domain::{Address, CallEnd, Phone, Transport};
use crate::ports::{LineEvent, LineEvents, LineId, MediaId};

/// The phones of one subscriber, ringing together until one answers.
pub(super) struct Ringing {
    phones: Vec<Party>,
    refusal: Option<CallEnd>,
    pub deadline: Instant,
}

/// What an event changed.
pub(super) enum Progress {
    Nothing,
    /// A phone rings.
    Rings,
    Answered(Party),
    /// Nobody will answer any more.
    Failed(CallEnd),
}

impl CallService {
    /// Make `phones` ring on behalf of `from`. What they are offered suits
    /// `other`, the person they will talk with, when it is known.
    pub(super) async fn start_ringing(
        &self,
        phones: &[Phone],
        from: &Address,
        other: Option<MediaId>,
        events: &LineEvents,
    ) -> Result<Ringing, CallEnd> {
        let mut ringing = Ringing {
            phones: Vec::with_capacity(phones.len()),
            refusal: None,
            deadline: Instant::now() + self.rules.ring_timeout,
        };
        for phone in phones {
            let private = phone.contact.transport == Transport::Tls;
            let prepared = async {
                let id = self.media.open(phone.contact.address.ip(), private).await?;
                let audio = Audio::new(id, self.media.clone());
                let offer = self.media.offer(id, other)?;
                Ok::<_, crate::ports::MediaError>((audio, offer))
            };
            match prepared.await {
                Ok((audio, offer)) => {
                    let line = self.lines.ring(phone, from, offer, events.clone());
                    ringing.phones.push(Party {
                        address: self.home.address_of(&phone.user),
                        line,
                        audio,
                        on_hold: false,
                    });
                }
                Err(error) => warn!(%error, user = phone.user, "phone could not be called"),
            }
        }
        if ringing.phones.is_empty() {
            return Err(CallEnd::failure(503, "no audio available"));
        }
        Ok(ringing)
    }

    /// Wait for someone to answer. `other` is the person already on the line,
    /// whose departure stops everything.
    pub(super) async fn ring(
        &self,
        task: &mut CallTask,
        phones: &[Phone],
        from: &Address,
        other: Option<&Party>,
    ) -> Result<Party, CallEnd> {
        let audio = other.map(|party| party.audio.id());
        let mut ringing = self
            .start_ringing(phones, from, audio, &task.events_tx)
            .await?;
        let result = loop {
            tokio::select! {
                Some((line, event)) = task.events.recv() => {
                    if let Some(other) = other.filter(|other| other.line == line) {
                        if self.is_departure(other, event).await {
                            break Err(CallEnd::failure(487, "caller hung up"));
                        }
                        continue;
                    }
                    match ringing.receive(self, &line, event).await {
                        Progress::Nothing => {}
                        Progress::Rings => {
                            self.registry.ringing(task.id);
                            if let Some(other) = other {
                                self.lines.show_ringing(&other.line).await;
                            }
                        }
                        Progress::Answered(party) => break Ok(party),
                        Progress::Failed(end) => break Err(end),
                    }
                }
                Some(order) = task.orders.recv() => {
                    // The others make no sense before the conversation.
                    if let Order::HangUp(reason) = order {
                        break Err(CallEnd::failure(487, reason));
                    }
                }
                () = sleep_until(ringing.deadline) => {
                    break Err(CallEnd::failure(480, "no answer"));
                }
            }
        };
        ringing.stop(self).await;
        result
    }

    /// Whether `event` is the departure of someone who waits. What else they
    /// ask for is postponed until they have someone to talk with.
    async fn is_departure(&self, party: &Party, event: LineEvent) -> bool {
        const TRY_AGAIN: u16 = 491;
        match event {
            LineEvent::Ended { .. } => return true,
            LineEvent::MediaOffered { .. } => {
                self.lines.answer_media(&party.line, Err(TRY_AGAIN)).await;
            }
            LineEvent::TransferRequested { .. } => {
                self.lines.report_transfer(&party.line, TRY_AGAIN).await;
            }
            _ => {}
        }
        false
    }
}

impl Ringing {
    /// Take an event of one of the phones.
    pub async fn receive(
        &mut self,
        service: &CallService,
        line: &LineId,
        event: LineEvent,
    ) -> Progress {
        let Some(index) = self.phones.iter().position(|phone| phone.line == *line) else {
            // A phone that stopped ringing when another answered.
            return Progress::Nothing;
        };
        let refusal = match event {
            LineEvent::Ringing => return Progress::Rings,
            LineEvent::Answered { sdp } => {
                let phone = self.phones.remove(index);
                let agreed = service
                    .media
                    .receive_answer(phone.audio.id(), sdp.as_deref().unwrap_or_default());
                match agreed {
                    Ok(()) => return Progress::Answered(phone),
                    Err(error) => {
                        warn!(%error, user = phone.address.user, "unusable answer of a phone");
                        service.hang_up_soon(phone);
                        CallEnd::failure(488, error.to_string())
                    }
                }
            }
            LineEvent::Ended { status, reason } => {
                self.phones.remove(index);
                let status = status.filter(|status| (400..700).contains(status));
                CallEnd::failure(status.unwrap_or(480), reason)
            }
            _ => return Progress::Nothing,
        };
        if refusal.status >= Some(600) {
            // The person refuses on all their phones (RFC 3261 §21.6).
            return Progress::Failed(CallEnd {
                reason: "declined".into(),
                ..refusal
            });
        }
        debug!(
            status = refusal.status,
            reason = refusal.reason,
            "a phone will not answer"
        );
        let refusal = match self.refusal.take() {
            Some(previous) => previous.most_informative(refusal),
            None => refusal,
        };
        if self.phones.is_empty() {
            return Progress::Failed(refusal);
        }
        self.refusal = Some(refusal);
        Progress::Nothing
    }

    /// Make the phones that still ring stop.
    pub async fn stop(self, service: &CallService) {
        for phone in self.phones {
            service.hang_up(phone).await;
        }
    }
}
