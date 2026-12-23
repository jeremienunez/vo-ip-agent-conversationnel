//! Two ways to leave one's place in a conversation:
//!
//! - "blind": the phones of the new person ring, and the conversation goes on
//!   until they answer;
//! - "attended": the one who leaves already talks with the new person in a
//!   second call, which hands that person over to the first.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;
use tracing::{debug, info};

use super::conversation::Conversation;
use super::party::{Party, Side};
use super::ringing::{Progress, Ringing};
use super::service::{HandOver, Order};
use crate::domain::{Address, CallEnd, Phone, Transfer};
use crate::ports::{DialogName, LineEvent, LineId};

/// Time left to the other call to hand its party over.
const HAND_OVER_TIMEOUT: Duration = Duration::from_secs(2);

const TRYING: u16 = 100;
const RINGING: u16 = 180;
const DONE: u16 = 200;
const NOT_POSSIBLE: u16 = 480;
const NO_SUCH_CALL: u16 = 481;

/// A transfer whose new person did not answer yet.
pub(super) struct PendingTransfer {
    /// Who leaves.
    pub by: Side,
    pub ringing: Ringing,
    leaver: Address,
    /// The phone of the one who leaves asked for it, and wants to know.
    reports: bool,
}

impl Conversation<'_> {
    /// A phone sends its correspondent to someone else.
    pub(super) async fn transfer_requested(
        &mut self,
        by: Side,
        target: Address,
        replaces: Option<DialogName>,
    ) {
        self.report(by, TRYING);
        if self.transfer.is_some() || self.party(by.other()).is_none() {
            return self.report(by, NOT_POSSIBLE);
        }
        if let Some(name) = replaces {
            return match self.fetch(by, &name).await {
                Ok(party) => {
                    let leaver = self.party(by).map(|party| party.address.clone());
                    let leaver = leaver.unwrap_or_else(|| party.address.clone());
                    self.replace(by, leaver, party, true).await;
                }
                Err(status) => self.report(by, status),
            };
        }
        let target = self.service.home.canonical(target);
        match self.service.reachable_phones(&target).await {
            Ok(phones) => self.start_transfer(by, &phones, true).await,
            Err(end) => {
                info!(%target, reason = end.reason, "transfer refused");
                self.report(by, end.status.unwrap_or(NOT_POSSIBLE));
            }
        }
    }

    /// The transfer was asked through the API.
    pub(super) async fn transfer_ordered(&mut self, by: Side, to: Address, phones: &[Phone]) {
        if self.transfer.is_some() || self.parties.iter().any(Option::is_none) {
            info!(%to, "transfer ignored: another one is in progress");
            return;
        }
        self.start_transfer(by, phones, false).await;
    }

    async fn start_transfer(&mut self, by: Side, phones: &[Phone], reports: bool) {
        let (Some(leaver), Some(kept)) = (self.party(by), self.party(by.other())) else {
            return;
        };
        let leaver = leaver.address.clone();
        let audio = Some(kept.audio.id());
        let ringing = self
            .service
            .start_ringing(phones, &kept.address, audio, &self.task.events_tx)
            .await;
        match ringing {
            Ok(ringing) => {
                self.transfer = Some(PendingTransfer {
                    by,
                    ringing,
                    leaver,
                    reports,
                });
            }
            Err(end) if reports => self.report(by, end.status.unwrap_or(NOT_POSSIBLE)),
            Err(end) => info!(reason = end.reason, "transfer failed"),
        }
    }

    /// Something happened on a phone that is not in the conversation.
    pub(super) async fn transfer_event(
        &mut self,
        line: &LineId,
        event: LineEvent,
    ) -> Option<CallEnd> {
        let transfer = self.transfer.as_mut()?;
        let (by, reports) = (transfer.by, transfer.reports);
        match transfer.ringing.receive(self.service, line, event).await {
            Progress::Nothing => None,
            Progress::Rings => {
                if reports {
                    self.report(by, RINGING);
                }
                None
            }
            Progress::Answered(party) => {
                let transfer = self.transfer.take()?;
                transfer.ringing.stop(self.service).await;
                self.replace(by, transfer.leaver, party, reports).await;
                None
            }
            Progress::Failed(end) => self.transfer_failed(&end).await,
        }
    }

    /// The new person will not come. The conversation goes on, unless the one
    /// who wanted to leave is already gone.
    pub(super) async fn transfer_failed(&mut self, end: &CallEnd) -> Option<CallEnd> {
        let transfer = self.transfer.take()?;
        transfer.ringing.stop(self.service).await;
        info!(reason = end.reason, "transfer failed");
        if self.party(transfer.by).is_none() {
            return Some(CallEnd::hang_up(format!("transfer failed: {}", end.reason)));
        }
        if transfer.reports {
            self.report(transfer.by, end.status.unwrap_or(NOT_POSSIBLE));
        }
        None
    }

    /// Put `new` in the place of `side`.
    async fn replace(&mut self, side: Side, leaver: Address, new: Party, reports: bool) {
        let service = self.service;
        let to = new.address.clone();
        service.seat(self.task.id, side, Some(&new));
        if let Some(old) = self.parties[side as usize].replace(new) {
            let lines = Arc::clone(&service.lines);
            tokio::spawn(async move {
                if reports {
                    lines.report_transfer(&old.line, DONE).await;
                }
                let _ = timeout(HAND_OVER_TIMEOUT, lines.hang_up(&old.line)).await;
            });
        }
        // Whoever was on hold, or agreed on something else, must be told.
        let suits = match &self.parties {
            [Some(a), Some(b)] => service.media.can_talk(a.audio.id(), b.audio.id()),
            _ => true,
        };
        for side in [side.other(), side] {
            let on_hold = self.party(side).is_some_and(|party| party.on_hold);
            if (on_hold || !suits) && self.propose(side).await {
                if let Some(party) = &mut self.parties[side as usize] {
                    party.on_hold = false;
                }
            }
        }
        self.connect();
        self.set_hold(side, false);
        let codec = self
            .party(side)
            .and_then(|party| service.media.codec(party.audio.id()));
        let transfer = Transfer { by: leaver, to };
        service.registry.transferred(self.task.id, transfer, codec);
    }

    // ----- Between two calls -----

    /// Ask the call that `by` names to give us the person they talk with
    /// there. The error is the status to report.
    async fn fetch(&self, by: Side, name: &DialogName) -> Result<Party, u16> {
        let service = self.service;
        let line = service.lines.find(name).ok_or(NO_SUCH_CALL)?;
        let call = service.call_of(&line).ok_or(NO_SUCH_CALL)?;
        let requester = self.party(by).ok_or(NOT_POSSIBLE)?.address.clone();
        if call == self.task.id {
            return Err(NOT_POSSIBLE);
        }
        let (reply, party) = oneshot::channel();
        let request = HandOver {
            line,
            requester,
            events: self.task.events_tx.clone(),
            reply,
        };
        service
            .order(call, Order::HandOver(request))
            .map_err(|_| NO_SUCH_CALL)?;
        match timeout(HAND_OVER_TIMEOUT, party).await {
            Ok(Ok(party)) => Ok(party),
            _ => Err(NOT_POSSIBLE),
        }
    }

    /// Give the person who talks with `request.line` to another call. This one
    /// then ends.
    pub(super) fn hand_over(&mut self, request: HandOver) -> Option<CallEnd> {
        let side = self.side_of(&request.line)?;
        // Nobody can take a call that is not theirs.
        let allowed = self
            .party(side)
            .is_some_and(|party| party.address == request.requester);
        if !allowed || self.transfer.is_some() {
            debug!(requester = %request.requester, "hand-over refused");
            return None;
        }
        let quality = self.measure();
        let given = self.parties[side.other() as usize].take()?;
        let line = given.line.clone();
        let lines = &self.service.lines;
        lines.listen(&line, request.events.clone());
        match request.reply.send(given) {
            Ok(()) => {
                // What that person did in the meantime.
                while let Ok((from, event)) = self.task.events.try_recv() {
                    if from == line {
                        let _ = request.events.send((from, event));
                    }
                }
                self.quality = Some(quality);
                Some(CallEnd::hang_up("transferred"))
            }
            Err(given) => {
                // The other call did not wait.
                lines.listen(&line, self.task.events_tx.clone());
                self.parties[side.other() as usize] = Some(given);
                None
            }
        }
    }

    /// Tell a phone how the transfer it asked for is going, without waiting
    /// for its acknowledgement.
    fn report(&self, side: Side, status: u16) {
        if let Some(party) = self.party(side) {
            let (lines, line) = (Arc::clone(&self.service.lines), party.line.clone());
            tokio::spawn(async move { lines.report_transfer(&line, status).await });
        }
    }
}
