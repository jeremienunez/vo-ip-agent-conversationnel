use std::sync::Arc;
use std::time::Duration;

use tokio::time::{interval, sleep, sleep_until, timeout, Instant, MissedTickBehavior};
use tracing::debug;

use super::messages::Messages;
use super::party::{Party, Side};
use super::service::{CallService, CallTask, Order};
use super::transfer::PendingTransfer;
use crate::domain::{CallEnd, CallQuality, LineQuality};
use crate::ports::{LineEvent, LineId};

/// Time left to a phone to accept a change of the audio. The other party
/// waits meanwhile.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(4);
const SILENCE_CHECK: Duration = Duration::from_secs(1);

/// Status that refuses a change of the audio.
const NOT_ACCEPTABLE: u16 = 488;
/// Status that asks to try the change again a little later.
const TRY_AGAIN: u16 = 491;

/// Two people talking.
pub(super) struct Conversation<'a> {
    pub service: &'a CallService,
    pub task: &'a mut CallTask,
    /// By [`Side`]. A place is empty while a transfer rings on behalf of
    /// someone who already left, or once a party joined another call.
    pub parties: [Option<Party>; 2],
    /// Who put the other on hold, by [`Side`].
    pub held_by: [bool; 2],
    /// What is passed on to each [`Side`].
    messages: [Messages; 2],
    pub transfer: Option<PendingTransfer>,
    /// Measured before the last party left for another call.
    pub quality: Option<CallQuality>,
}

impl<'a> Conversation<'a> {
    pub fn new(
        service: &'a CallService,
        task: &'a mut CallTask,
        caller: Party,
        callee: Party,
    ) -> Self {
        service.seat(task.id, Side::Caller, Some(&caller));
        service.seat(task.id, Side::Callee, Some(&callee));
        Self {
            service,
            task,
            parties: [Some(caller), Some(callee)],
            held_by: [false; 2],
            messages: [(); 2].map(|()| Messages::new(Arc::clone(&service.lines))),
            transfer: None,
            quality: None,
        }
    }

    /// Follow the conversation until its end, and hang up everyone.
    pub async fn run(mut self) -> (CallEnd, CallQuality) {
        let end = self.follow().await;
        let quality = self.quality.unwrap_or_else(|| self.measure());
        if let Some(transfer) = self.transfer.take() {
            transfer.ringing.stop(self.service).await;
        }
        for side in Side::BOTH {
            self.service.seat(self.task.id, side, None);
        }
        let [caller, callee] = self.parties;
        let leave = |party: Option<Party>| async {
            if let Some(party) = party {
                self.service.hang_up(party).await;
            }
        };
        tokio::join!(leave(caller), leave(callee));
        (end, quality)
    }

    async fn follow(&mut self) -> CallEnd {
        let too_long = sleep(self.service.rules.max_duration);
        tokio::pin!(too_long);
        let mut silence_check = interval(SILENCE_CHECK);
        silence_check.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let no_answer = self.transfer.as_ref().map(|t| t.ringing.deadline);
            let end = tokio::select! {
                Some((line, event)) = self.task.events.recv() => self.receive(line, event).await,
                Some(order) = self.task.orders.recv() => self.obey(order).await,
                () = until(no_answer) => {
                    self.transfer_failed(&CallEnd::failure(480, "no answer")).await
                }
                _ = silence_check.tick() => self.is_silent().then(|| {
                    CallEnd::hang_up("no audio received")
                }),
                () = &mut too_long => Some(CallEnd::hang_up("maximum duration reached")),
            };
            if let Some(end) = end {
                return end;
            }
        }
    }

    /// React to a phone. Returns the end of the call, if this is it.
    async fn receive(&mut self, line: LineId, event: LineEvent) -> Option<CallEnd> {
        let Some(side) = self.side_of(&line) else {
            return self.transfer_event(&line, event).await;
        };
        match event {
            LineEvent::Ended { reason, .. } => return self.departure(side, &reason),
            LineEvent::MediaOffered { sdp } => self.change_audio(side, sdp).await,
            LineEvent::MediaAnswered { sdp } => {
                if let Some(party) = self.party(side) {
                    let audio = party.audio.id();
                    if let Err(error) = self.service.media.receive_answer(audio, &sdp) {
                        debug!(%error, party = side.name(), "unusable session description");
                    }
                    self.connect();
                }
            }
            LineEvent::TransferRequested { target, replaces } => {
                self.transfer_requested(side, target, replaces).await;
            }
            LineEvent::Info { content_type, body } => {
                if let Some(other) = self.party(side.other()) {
                    let messages = &self.messages[side.other() as usize];
                    messages.pass_on(other.line.clone(), content_type, body);
                }
            }
            LineEvent::Ringing | LineEvent::Answered { .. } => {}
        }
        None
    }

    async fn obey(&mut self, order: Order) -> Option<CallEnd> {
        match order {
            Order::HangUp(reason) => Some(CallEnd::hang_up(reason)),
            Order::Transfer { by, to, phones } => {
                self.transfer_ordered(by, to, &phones).await;
                None
            }
            Order::HandOver(request) => self.hand_over(request),
        }
    }

    fn departure(&mut self, side: Side, reason: &str) -> Option<CallEnd> {
        let leaves_place = |transfer: &&mut PendingTransfer| transfer.by == side;
        if let Some(transfer) = self.transfer.as_mut().filter(leaves_place) {
            // Did not wait for the end of the transfer, as phones often do.
            transfer.reports = None;
            self.service.seat(self.task.id, side, None);
            self.parties[side as usize] = None;
            return None;
        }
        Some(CallEnd::hang_up(format!("{} {reason}", side.name())))
    }

    // ----- Audio -----

    /// A phone wants to change the audio: another codec, another address, or
    /// a hold. The other phone has its say.
    async fn change_audio(&mut self, side: Side, sdp: Option<String>) {
        let service = self.service;
        let (Some(party), Some(other)) = (self.party(side), self.party(side.other())) else {
            // Alone for the time of a transfer.
            if let Some(party) = self.party(side) {
                let lines = &service.lines;
                lines.answer_media(&party.line, Err(TRY_AGAIN)).await;
            }
            return;
        };
        let (line, audio, other) = (party.line.clone(), party.audio.id(), other.audio.id());

        let Some(sdp) = sdp else {
            // It wants a proposal. Its answer comes as an event.
            let offer = service.media.offer(audio, Some(other));
            let offer = offer.map_err(|_| NOT_ACCEPTABLE);
            return service.lines.answer_media(&line, offer).await;
        };
        let wanted = match service.media.receive_offer(audio, &sdp) {
            Ok(wanted) => wanted,
            Err(error) => {
                debug!(%error, party = side.name(), "change of the audio refused");
                return service.lines.answer_media(&line, Err(NOT_ACCEPTABLE)).await;
            }
        };
        // A mere sign of life must not disturb the other phone. If it refuses
        // the change, the first one is answered with what still holds.
        if wanted.changes && self.propose(side.other()).await {
            if let Some(other) = &mut self.parties[side.other() as usize] {
                other.on_hold = wanted.holds;
            }
        }
        let answer = service.media.answer(audio, other);
        let accepted = answer.is_ok();
        self.connect();
        let answer = answer.map_err(|_| NOT_ACCEPTABLE);
        service.lines.answer_media(&line, answer).await;
        if accepted {
            self.set_hold(side, wanted.holds);
        }
    }

    /// Propose to a phone what suits the other one. Returns whether it
    /// accepted.
    pub(super) async fn propose(&self, side: Side) -> bool {
        let (Some(party), Some(other)) = (self.party(side), self.party(side.other())) else {
            return false;
        };
        let media = &self.service.media;
        let audio = party.audio.id();
        let accepted = async {
            let offer = media
                .offer(audio, Some(other.audio.id()))
                .map_err(|error| error.to_string())?;
            let exchange = self.service.lines.offer_media(&party.line, &offer);
            let answer = timeout(CHANGE_TIMEOUT, exchange)
                .await
                .map_err(|_| "no answer".to_string())?
                .map_err(|error| error.to_string())?
                .ok_or("no session description")?;
            media
                .receive_answer(audio, &answer)
                .map_err(|error| error.to_string())
        };
        let accepted: Result<(), String> = accepted.await;
        if let Err(error) = &accepted {
            debug!(
                error,
                party = side.name(),
                "change of the audio not accepted"
            );
        }
        accepted.is_ok()
    }

    pub(super) fn connect(&self) {
        if let [Some(caller), Some(callee)] = &self.parties {
            let media = &self.service.media;
            media.connect(caller.audio.id(), callee.audio.id());
        }
    }

    /// Note that `side` puts the other on hold, or takes them back.
    pub(super) fn set_hold(&mut self, side: Side, holds: bool) {
        let before = self.is_held();
        self.held_by[side as usize] = holds;
        if self.is_held() != before {
            self.service.registry.held(self.task.id, holds);
        }
    }

    fn is_held(&self) -> bool {
        self.held_by.contains(&true)
    }

    /// Whether nobody was heard for too long, which means that both phones
    /// disappeared.
    fn is_silent(&self) -> bool {
        let limit = self.service.rules.silence_timeout;
        if limit.is_zero() || self.is_held() {
            return false;
        }
        let silent = |party: &Party| self.service.media.idle_for(party.audio.id()) > limit;
        self.parties.iter().flatten().all(silent)
    }

    // ----- Helpers -----

    pub(super) fn party(&self, side: Side) -> Option<&Party> {
        self.parties[side as usize].as_ref()
    }

    pub(super) fn side_of(&self, line: &LineId) -> Option<Side> {
        let sits = |side: &Side| self.party(*side).is_some_and(|party| party.line == *line);
        Side::BOTH.into_iter().find(sits)
    }

    pub(super) fn measure(&self) -> CallQuality {
        let quality = |side| {
            self.party(side).map_or(LineQuality::default(), |party| {
                self.service.media.quality(party.audio.id())
            })
        };
        CallQuality {
            caller: quality(Side::Caller),
            callee: quality(Side::Callee),
        }
    }
}

/// Resolve at `deadline`, or never.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
