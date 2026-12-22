//! Back-to-back user agent: connects two phones and stays between them.
//!
//! Every call has its own task, which owns its two legs. The task reacts to
//! the signals of the legs, to hang-up requests and to timeouts, and is the
//! only place where the state of the call changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use rvoip_sip::{SessionId, UnifiedCoordinator};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout, Instant};
use tracing::{debug, info, info_span, warn, Instrument};
use uuid::Uuid;

use voip_common::{Result, VoipError};
use voip_media::{MediaRelay, SessionQuality};

use crate::accounts::Accounts;
use crate::calls::{CallDirection, CallEnd, Calls};
use crate::config::SipConfig;
use crate::legs::{LegRouter, LegSender, LegSignal};
use crate::location::{Binding, LocationService};
use crate::uri::SipAddress;

/// Time left to a leg to acknowledge the end of its dialog.
const HANGUP_GRACE: Duration = Duration::from_secs(2);

/// Channels of one call task.
struct CallTask {
    id: Uuid,
    signals_tx: LegSender,
    signals: mpsc::UnboundedReceiver<(SessionId, LegSignal)>,
    /// Hang-up requests, with their reason.
    control: mpsc::UnboundedReceiver<String>,
}

/// Connects calls. Shared by the SIP handler and the gRPC interface.
pub struct CallEngine {
    config: SipConfig,
    coordinator: Arc<UnifiedCoordinator>,
    relay: Arc<MediaRelay>,
    accounts: Arc<Accounts>,
    location: Arc<LocationService>,
    calls: Arc<Calls>,
    legs: Arc<LegRouter>,
    controls: DashMap<Uuid, mpsc::UnboundedSender<String>>,
    closing: AtomicBool,
}

impl CallEngine {
    pub fn new(
        config: SipConfig,
        coordinator: Arc<UnifiedCoordinator>,
        relay: Arc<MediaRelay>,
        accounts: Arc<Accounts>,
        location: Arc<LocationService>,
        calls: Arc<Calls>,
        legs: Arc<LegRouter>,
    ) -> Self {
        Self {
            config,
            coordinator,
            relay,
            accounts,
            location,
            calls,
            legs,
            controls: DashMap::new(),
            closing: AtomicBool::new(false),
        }
    }

    /// Phones on which `callee` can be reached.
    ///
    /// The error is the SIP failure to send back to the caller.
    pub async fn resolve(&self, callee: &SipAddress) -> std::result::Result<Vec<Binding>, CallEnd> {
        // Only the subscribers of this server can be called: relaying to
        // other domains would make it an open relay.
        if !self.config.is_local_host(&callee.host) {
            return Err(CallEnd::failure(404, "unknown domain"));
        }
        let phones = self.location.lookup(&callee.user);
        if !phones.is_empty() {
            return Ok(phones);
        }
        match self.accounts.exists(&callee.user).await {
            Ok(true) => Err(CallEnd::failure(480, "callee is not registered")),
            Ok(false) => Err(CallEnd::failure(404, "unknown subscriber")),
            Err(error) => {
                warn!(%error, "account lookup failed");
                Err(CallEnd::failure(500, "account store unavailable"))
            }
        }
    }

    /// Address under which a subscriber appears to the others.
    pub fn address_of(&self, user: &str) -> SipAddress {
        SipAddress::new(user, &self.config.domain)
    }

    /// Longest time an unanswered call can stay in the hands of the engine.
    pub fn answer_deadline(&self) -> Duration {
        self.config.ring_timeout + Duration::from_secs(10)
    }

    /// Whether new calls are refused because the service is stopping.
    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// Connect a call received from a phone. The INVITE of `caller_leg` must
    /// still be unanswered: this task answers it.
    pub fn connect(
        self: &Arc<Self>,
        caller_leg: SessionId,
        sip_call_id: String,
        caller: SipAddress,
        callee: SipAddress,
    ) -> Uuid {
        let (id, mut call) = self.open(sip_call_id, &caller, &callee, CallDirection::Inbound);
        self.legs.attach(&caller_leg, call.signals_tx.clone());
        let engine = Arc::clone(self);
        tokio::spawn(
            async move {
                let (end, quality) = engine
                    .run_inbound(&mut call, &caller_leg, &caller, &callee)
                    .await;
                engine.close(id, end, quality);
            }
            .instrument(info_span!("call", call_id = %id)),
        );
        id
    }

    /// Call two subscribers and put them in communication: the phones of
    /// `caller` ring first, then those of `callee`.
    ///
    /// Fails at once when one of them has no phone to ring.
    pub async fn originate(
        self: &Arc<Self>,
        caller: SipAddress,
        callee: SipAddress,
    ) -> Result<Uuid> {
        if self.is_closing() {
            return Err(VoipError::Unavailable("the service is stopping".into()));
        }
        for party in [&caller, &callee] {
            self.resolve(party).await.map_err(|end| VoipError::Sip {
                code: end.status.unwrap_or(500),
                reason: format!("{}: {}", party.user, end.reason),
            })?;
        }
        let (id, mut call) = self.open(String::new(), &caller, &callee, CallDirection::Outbound);
        let engine = Arc::clone(self);
        tokio::spawn(
            async move {
                let (end, quality) = engine.run_outbound(&mut call, &caller, &callee).await;
                engine.close(id, end, quality);
            }
            .instrument(info_span!("call", call_id = %id)),
        );
        Ok(id)
    }

    /// Ask a call to stop, whatever its state.
    pub fn hang_up(&self, id: Uuid, reason: &str) -> Result<()> {
        self.controls
            .get(&id)
            .filter(|control| control.send(reason.to_string()).is_ok())
            .map(|_| ())
            .ok_or_else(|| VoipError::NotFound(format!("call {id}")))
    }

    /// Refuse new calls, hang up the others and wait for them to finish.
    pub async fn shut_down(&self, deadline: Duration) {
        self.closing.store(true, Ordering::SeqCst);
        let calls: Vec<Uuid> = self.controls.iter().map(|entry| *entry.key()).collect();
        info!(calls = calls.len(), "hanging up the live calls");
        for id in calls {
            let _ = self.hang_up(id, "service stopping");
        }
        let finished = async {
            while !self.controls.is_empty() {
                sleep(Duration::from_millis(50)).await;
            }
        };
        if timeout(deadline, finished).await.is_err() {
            warn!(
                calls = self.controls.len(),
                "some calls did not finish in time"
            );
        }
    }

    fn open(
        &self,
        sip_call_id: String,
        caller: &SipAddress,
        callee: &SipAddress,
        direction: CallDirection,
    ) -> (Uuid, CallTask) {
        let id = Uuid::now_v7();
        let (signals_tx, signals) = mpsc::unbounded_channel();
        let (control_tx, control) = mpsc::unbounded_channel();
        self.controls.insert(id, control_tx);
        // An outbound call has no SIP dialog yet: it goes by its own id.
        let sip_call_id = if sip_call_id.is_empty() {
            id.to_string()
        } else {
            sip_call_id
        };
        self.calls
            .start(id, sip_call_id, caller.clone(), callee.clone(), direction);
        let task = CallTask {
            id,
            signals_tx,
            signals,
            control,
        };
        (id, task)
    }

    fn close(&self, id: Uuid, end: CallEnd, quality: Option<SessionQuality>) {
        self.calls.finish(id, end, quality);
        self.controls.remove(&id);
    }

    async fn run_inbound(
        &self,
        call: &mut CallTask,
        caller_leg: &SessionId,
        caller: &SipAddress,
        callee: &SipAddress,
    ) -> (CallEnd, Option<SessionQuality>) {
        let result = match self.resolve(callee).await {
            Ok(phones) => self.ring(call, caller, &phones, Some(caller_leg)).await,
            Err(end) => Err(end),
        };
        let callee_leg = match result {
            Ok(leg) => leg,
            Err(end) => {
                self.refuse(caller_leg, &end).await;
                return (end, None);
            }
        };
        if let Err(error) = self.coordinator.accept_call(caller_leg).await {
            // Typically a CANCEL that crossed the answer of the callee.
            debug!(%error, "the caller could not be answered");
            self.release(caller_leg).await;
            self.release(&callee_leg).await;
            return (CallEnd::failure(487, "caller hung up"), None);
        }
        self.talk(call, caller_leg, &callee_leg).await
    }

    async fn run_outbound(
        &self,
        call: &mut CallTask,
        caller: &SipAddress,
        callee: &SipAddress,
    ) -> (CallEnd, Option<SessionQuality>) {
        let caller_leg = match self.resolve(caller).await {
            Ok(phones) => self.ring(call, callee, &phones, None).await,
            Err(end) => Err(end),
        };
        let caller_leg = match caller_leg {
            Ok(leg) => leg,
            Err(end) => return (end, None),
        };
        let callee_leg = match self.resolve(callee).await {
            Ok(phones) => self.ring(call, caller, &phones, Some(&caller_leg)).await,
            Err(end) => Err(end),
        };
        match callee_leg {
            Ok(callee_leg) => self.talk(call, &caller_leg, &callee_leg).await,
            Err(end) => {
                self.release(&caller_leg).await;
                (end, None)
            }
        }
    }

    /// Ring `phones` together until one answers. `other` is the party already
    /// on the line, whose departure stops the ringing.
    async fn ring(
        &self,
        call: &mut CallTask,
        from: &SipAddress,
        phones: &[Binding],
        other: Option<&SessionId>,
    ) -> std::result::Result<SessionId, CallEnd> {
        let mut ringing = Vec::with_capacity(phones.len());
        for phone in phones {
            match self
                .coordinator
                .invite(Some(from.to_string()), phone.target.as_str())
                .send()
                .await
            {
                Ok(leg) => {
                    self.legs.attach(&leg, call.signals_tx.clone());
                    ringing.push(leg);
                }
                Err(error) => warn!(%error, user = phone.user, "phone could not be called"),
            }
        }

        let deadline = sleep(self.config.ring_timeout);
        tokio::pin!(deadline);
        let mut refusal: Option<(u16, String)> = None;
        let result = loop {
            if ringing.is_empty() {
                let (status, reason) =
                    refusal.unwrap_or((480, "no phone could be reached".to_string()));
                break Err(CallEnd::failure(status, reason));
            }
            tokio::select! {
                Some((leg, signal)) = call.signals.recv() => {
                    if Some(&leg) == other {
                        if let LegSignal::Gone { .. } = signal {
                            break Err(CallEnd::failure(487, "caller hung up"));
                        }
                        continue;
                    }
                    match signal {
                        LegSignal::Ringing => self.calls.ringing(call.id),
                        LegSignal::Answered if ringing.contains(&leg) => {
                            ringing.retain(|other| *other != leg);
                            break Ok(leg);
                        }
                        LegSignal::Gone { status, reason } if ringing.contains(&leg) => {
                            ringing.retain(|other| *other != leg);
                            self.legs.detach(&leg);
                            let status = status.filter(|s| (400..700).contains(s)).unwrap_or(480);
                            refusal = Some(prefer_refusal(refusal, (status, reason)));
                            if status >= 600 {
                                // "Everywhere" refusal (RFC 3261 §21.6).
                                break Err(CallEnd::failure(status, "declined"));
                            }
                        }
                        _ => {}
                    }
                }
                Some(reason) = call.control.recv() => break Err(CallEnd::failure(487, reason)),
                () = &mut deadline => break Err(CallEnd::failure(480, "no answer")),
            }
        };
        // The other phones stop ringing. The party already on the line does
        // not wait for them to acknowledge it.
        let releases = ringing.into_iter().map(|leg| {
            self.legs.detach(&leg);
            let coordinator = Arc::clone(&self.coordinator);
            tokio::spawn(async move { end_dialog(&coordinator, &leg).await })
        });
        let releases: Vec<_> = releases.collect();
        if result.is_err() {
            for release in releases {
                let _ = release.await;
            }
        }
        result
    }

    /// Relay the media of two answered legs until one party leaves.
    async fn talk(
        &self,
        call: &mut CallTask,
        caller_leg: &SessionId,
        callee_leg: &SessionId,
    ) -> (CallEnd, Option<SessionQuality>) {
        let end = match self.relay.start(call.id, caller_leg, callee_leg).await {
            Ok(()) => {
                let codec = self
                    .coordinator
                    .negotiated_media(caller_leg)
                    .await
                    .ok()
                    .flatten()
                    .map(|media| media.codec);
                self.calls.answered(call.id, codec);
                self.conversation(call, caller_leg, callee_leg).await
            }
            Err(error) => {
                warn!(%error, "media could not be connected");
                CallEnd::failure(500, "media could not be connected")
            }
        };
        let quality = self.relay.stop_session(call.id).await;
        tokio::join!(self.release(caller_leg), self.release(callee_leg));
        (end, quality)
    }

    async fn conversation(
        &self,
        call: &mut CallTask,
        caller_leg: &SessionId,
        callee_leg: &SessionId,
    ) -> CallEnd {
        let deadline = tokio::time::sleep_until(Instant::now() + self.config.max_call_duration);
        tokio::pin!(deadline);
        // Party that put the other one on hold.
        let mut holder: Option<SessionId> = None;
        loop {
            tokio::select! {
                Some((leg, signal)) = call.signals.recv() => {
                    let (name, peer) = if leg == *caller_leg {
                        ("caller", callee_leg)
                    } else if leg == *callee_leg {
                        ("callee", caller_leg)
                    } else {
                        // A phone that stopped ringing when another answered.
                        continue;
                    };
                    match signal {
                        LegSignal::Gone { status: None, .. } => {
                            return CallEnd::hangup(format!("{name} hung up"));
                        }
                        LegSignal::Gone { status: Some(status), reason } => {
                            return CallEnd::hangup(format!("{name} lost: {status} {reason}"));
                        }
                        LegSignal::Held if holder.is_none() => {
                            holder = Some(leg);
                            self.calls.held(call.id, true);
                            if let Err(error) = self.coordinator.hold(peer).await {
                                debug!(%error, "hold was not relayed");
                            }
                        }
                        LegSignal::Resumed if holder.as_ref() == Some(&leg) => {
                            holder = None;
                            if let Err(error) = self.coordinator.resume(peer).await {
                                debug!(%error, "resume was not relayed");
                            }
                            self.calls.held(call.id, false);
                        }
                        _ => {}
                    }
                }
                Some(reason) = call.control.recv() => return CallEnd::hangup(reason),
                () = &mut deadline => return CallEnd::hangup("maximum duration reached"),
            }
        }
    }

    /// Send the final refusal to a caller who is still waiting.
    async fn refuse(&self, leg: &SessionId, end: &CallEnd) {
        self.legs.detach(leg);
        let status = end.status.unwrap_or(500);
        if let Err(error) = self
            .coordinator
            .reject(leg)
            .with_status(status)
            .with_reason(reason_phrase(status))
            .send()
            .await
        {
            // Expected when the caller hung up first.
            debug!(%error, status, "refusal not sent");
        }
    }

    /// End a leg, whatever its state.
    async fn release(&self, leg: &SessionId) {
        self.legs.detach(leg);
        end_dialog(&self.coordinator, leg).await;
    }
}

/// Send the BYE or the CANCEL that ends `leg`.
async fn end_dialog(coordinator: &UnifiedCoordinator, leg: &SessionId) {
    match timeout(HANGUP_GRACE, coordinator.hangup(leg)).await {
        Ok(Ok(())) => {}
        // The dialog is already over.
        Ok(Err(error)) => debug!(%error, "leg already released"),
        Err(_) => warn!("a phone did not acknowledge the end of the call"),
    }
}

/// Of two refusals, the one that tells the caller the most.
fn prefer_refusal(previous: Option<(u16, String)>, new: (u16, String)) -> (u16, String) {
    let rank = |status: u16| match status {
        600.. => 0,
        486 => 1,
        408 | 480 => 3,
        400..=499 => 2,
        _ => 4,
    };
    match previous {
        Some(previous) if rank(previous.0) <= rank(new.0) => previous,
        _ => new,
    }
}

/// Standard phrase of the statuses this server sends.
pub fn reason_phrase(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        480 => "Temporarily Unavailable",
        486 => "Busy Here",
        487 => "Request Terminated",
        488 => "Not Acceptable Here",
        500 => "Server Internal Error",
        503 => "Service Unavailable",
        600 => "Busy Everywhere",
        603 => "Decline",
        _ => "Call Failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_informative_refusal_wins() {
        let pick = |statuses: &[u16]| {
            statuses
                .iter()
                .fold(None, |best, status| {
                    Some(prefer_refusal(best, (*status, String::new())))
                })
                .unwrap()
                .0
        };
        assert_eq!(pick(&[480, 486]), 486);
        assert_eq!(pick(&[486, 480, 503]), 486);
        assert_eq!(pick(&[503, 488]), 488);
        assert_eq!(pick(&[486, 603]), 603);
        assert_eq!(pick(&[503]), 503);
    }
}
