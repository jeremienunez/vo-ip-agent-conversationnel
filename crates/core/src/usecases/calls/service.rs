use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep, timeout};
use tracing::{debug, info, info_span, warn, Instrument};
use uuid::Uuid;

use super::conversation::Conversation;
use super::party::{Audio, Party, Side};
use super::registry::CallRegistry;
use crate::domain::{Address, Call, CallEnd, CallOrigin, CallQuality, HomeDomain, Phone};
use crate::ports::{
    AccountStore, LineEvent, LineEvents, LineId, MediaError, MediaGateway, MediaId, PhoneLines,
};
use crate::usecases::PhoneBook;
use crate::CoreError;

/// Why the calls end when the service stops.
const STOPPING: &str = "service stopping";
/// Time left to a phone to acknowledge the end of a call.
const HANG_UP_GRACE: Duration = Duration::from_secs(2);

/// Limits that apply to every call.
#[derive(Debug, Clone, Copy)]
pub struct CallRules {
    /// How long phones ring before the call is given up.
    pub ring_timeout: Duration,
    /// Calls are cut after this duration.
    pub max_duration: Duration,
    /// Calls in which nobody is heard for this long are cut. Zero disables the
    /// check.
    pub silence_timeout: Duration,
}

/// What the calls rely on.
#[derive(Clone)]
pub struct CallTools {
    pub lines: Arc<dyn PhoneLines>,
    pub media: Arc<dyn MediaGateway>,
    pub accounts: Arc<dyn AccountStore>,
    pub phones: Arc<PhoneBook>,
    pub registry: Arc<CallRegistry>,
}

/// A call received from a phone whose user is known. It still waits for an
/// answer.
#[derive(Debug, Clone)]
pub struct IncomingCall {
    pub line: LineId,
    pub sip_call_id: String,
    pub caller: Address,
    pub callee: Address,
    /// Where the messages of the phone come from.
    pub phone_ip: IpAddr,
    /// Nobody can read these messages on the way.
    pub private: bool,
    /// Session description, when the phone gave one.
    pub sdp: Option<String>,
}

/// Something asked to a call from the outside.
pub(super) enum Order {
    HangUp(String),
    Transfer {
        by: Side,
        to: Address,
        phones: Vec<Phone>,
    },
    HandOver(HandOver),
}

/// Another call takes over the person who talks with `line`.
pub(super) struct HandOver {
    pub line: LineId,
    /// Who asks. It must be the person on `line`.
    pub requester: Address,
    /// Where the events of that person must go.
    pub events: LineEvents,
    pub reply: oneshot::Sender<Party>,
}

/// Channels of the task of one call.
pub(super) struct CallTask {
    pub id: Uuid,
    pub events_tx: LineEvents,
    pub events: mpsc::UnboundedReceiver<(LineId, LineEvent)>,
    pub orders: mpsc::UnboundedReceiver<Order>,
}

/// What the rest of the service knows of a call.
struct LiveCall {
    orders: mpsc::UnboundedSender<Order>,
    /// The parties in conversation, by [`Side`].
    seats: [Option<Seat>; 2],
}

#[derive(Clone)]
struct Seat {
    user: String,
    line: LineId,
    audio: MediaId,
}

/// Connects the calls.
pub struct CallService {
    pub(super) rules: CallRules,
    pub(super) home: HomeDomain,
    pub(super) lines: Arc<dyn PhoneLines>,
    pub(super) media: Arc<dyn MediaGateway>,
    pub(super) registry: Arc<CallRegistry>,
    accounts: Arc<dyn AccountStore>,
    phones: Arc<PhoneBook>,
    live: DashMap<Uuid, LiveCall>,
    closing: AtomicBool,
}

impl CallService {
    pub fn new(rules: CallRules, home: HomeDomain, tools: CallTools) -> Arc<Self> {
        Arc::new(Self {
            rules,
            home,
            lines: tools.lines,
            media: tools.media,
            registry: tools.registry,
            accounts: tools.accounts,
            phones: tools.phones,
            live: DashMap::new(),
            closing: AtomicBool::new(false),
        })
    }

    /// Phones on which `callee` can be reached. The error is what to answer to
    /// the caller.
    pub async fn reachable_phones(&self, callee: &Address) -> Result<Vec<Phone>, CallEnd> {
        // Only the subscribers of this service can be called: relaying to
        // other domains would let anyone use it to hide.
        if !self.home.owns(&callee.host) {
            return Err(CallEnd::failure(404, "unknown domain"));
        }
        let phones = self.phones.phones_of(&callee.user);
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

    /// Whether new calls are refused because the service is stopping.
    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// Connect a call received from a phone.
    pub fn receive(self: &Arc<Self>, call: IncomingCall) -> Uuid {
        let id = Uuid::now_v7();
        let mut task = self.open(Call::new(
            id,
            call.sip_call_id.clone(),
            call.caller.clone(),
            call.callee.clone(),
            CallOrigin::Phone,
        ));
        self.lines.listen(&call.line, task.events_tx.clone());
        let service = Arc::clone(self);
        tokio::spawn(
            async move {
                let end = service.run_received(&mut task, call).await;
                service.close(id, end);
            }
            .instrument(info_span!("call", call_id = %id)),
        );
        id
    }

    /// Call two subscribers and put them in communication: the phones of
    /// `caller` ring first, then those of `callee`.
    ///
    /// Fails at once when one of them has no phone to ring.
    pub async fn place(
        self: &Arc<Self>,
        caller: Address,
        callee: Address,
    ) -> Result<Uuid, CoreError> {
        if self.is_closing() {
            return Err(CoreError::Stopping);
        }
        for party in [&caller, &callee] {
            self.reachable_phones(party)
                .await
                .map_err(|end| unreachable(party, end))?;
        }
        let id = Uuid::now_v7();
        // There is no SIP dialog yet: the call goes by its own identifier.
        let mut task = self.open(Call::new(
            id,
            id.to_string(),
            caller.clone(),
            callee.clone(),
            CallOrigin::Api,
        ));
        let service = Arc::clone(self);
        tokio::spawn(
            async move {
                let end = service.run_placed(&mut task, &caller, &callee).await;
                service.close(id, end);
            }
            .instrument(info_span!("call", call_id = %id)),
        );
        Ok(id)
    }

    /// Give the place of a party to someone else. `by` is the user who leaves,
    /// by default the callee. Returns once the phones of `to` are about to
    /// ring: the parties keep talking until one is answered.
    pub async fn transfer(&self, id: Uuid, by: Option<&str>, to: Address) -> Result<(), CoreError> {
        let seats = self
            .live
            .get(&id)
            .map(|call| call.seats.clone())
            .ok_or(CoreError::UnknownCall(id))?;
        let [Some(caller), Some(callee)] = seats else {
            return Err(CoreError::WrongStage(
                "only an answered call can be transferred",
            ));
        };
        let by = match by {
            None => Side::Callee,
            Some(user) if user == callee.user => Side::Callee,
            Some(user) if user == caller.user => Side::Caller,
            Some(_) => return Err(CoreError::WrongStage("this user is not in the call")),
        };
        let phones = self
            .reachable_phones(&to)
            .await
            .map_err(|end| unreachable(&to, end))?;
        self.order(id, Order::Transfer { by, to, phones })
    }

    /// End a call, whatever its state.
    pub fn end(&self, id: Uuid, reason: &str) -> Result<(), CoreError> {
        self.order(id, Order::HangUp(reason.to_string()))
    }

    /// Quality measured so far. `None` when nobody talks yet.
    pub fn quality(&self, id: Uuid) -> Option<CallQuality> {
        let [caller, callee] = self.live.get(&id)?.seats.clone();
        CallQuality {
            caller: self.media.quality(caller?.audio),
            callee: self.media.quality(callee?.audio),
        }
        .measured()
    }

    /// Users who are on the line now, whoever was called at first.
    pub fn users_on_line(&self, id: Uuid) -> Vec<String> {
        let seats = self.live.get(&id).map(|call| call.seats.clone());
        let seated = seats.into_iter().flatten().flatten();
        seated.map(|seat| seat.user).collect()
    }

    /// Number of calls in which people talk.
    pub fn conversations(&self) -> usize {
        let talking = |call: &LiveCall| call.seats.iter().all(Option::is_some);
        self.live.iter().filter(|call| talking(call)).count()
    }

    /// Refuse new calls, hang up the others and wait for them to finish.
    pub async fn shut_down(&self, deadline: Duration) {
        self.closing.store(true, Ordering::SeqCst);
        let calls: Vec<Uuid> = self.live.iter().map(|call| *call.key()).collect();
        info!(calls = calls.len(), "hanging up the live calls");
        for id in calls {
            let _ = self.end(id, STOPPING);
        }
        let finished = async {
            while !self.live.is_empty() {
                sleep(Duration::from_millis(50)).await;
            }
        };
        if timeout(deadline, finished).await.is_err() {
            warn!(calls = self.live.len(), "some calls did not finish in time");
        }
    }

    // ----- Life of a call -----

    fn open(&self, call: Call) -> CallTask {
        let id = call.id;
        let (events_tx, events) = mpsc::unbounded_channel();
        let (orders_tx, orders) = mpsc::unbounded_channel();
        let live = LiveCall {
            orders: orders_tx,
            seats: [None, None],
        };
        self.live.insert(id, live);
        self.registry.start(call);
        if self.is_closing() {
            // Too late to be among those that `shut_down` hangs up.
            let _ = self.end(id, STOPPING);
        }
        CallTask {
            id,
            events_tx,
            events,
            orders,
        }
    }

    fn close(&self, id: Uuid, (end, quality): (CallEnd, Option<CallQuality>)) {
        self.registry.finish(id, end, quality);
        self.live.remove(&id);
    }

    async fn run_received(
        &self,
        task: &mut CallTask,
        call: IncomingCall,
    ) -> (CallEnd, Option<CallQuality>) {
        let line = call.line.clone();
        let offered = call.sdp.is_some();
        let ready = async {
            let phones = self.reachable_phones(&call.callee).await?;
            let caller = self.welcome(call).await.map_err(no_audio)?;
            let callee = self
                .ring(task, &phones, &caller.address, Some(&caller))
                .await?;
            Ok((caller, callee))
        };
        let (caller, callee) = match ready.await {
            Ok(parties) => parties,
            Err(end) => {
                let end: CallEnd = end;
                self.lines.refuse(&line, end.status.unwrap_or(500)).await;
                return (end, None);
            }
        };

        let (from, to) = (caller.audio.id(), callee.audio.id());
        let sdp = if offered {
            self.media.answer(from, to)
        } else {
            self.media.offer(from, Some(to))
        };
        let sdp = match sdp {
            Ok(sdp) => sdp,
            Err(error) => {
                self.lines.refuse(&line, 488).await;
                self.hang_up(callee).await;
                return (no_audio(error), None);
            }
        };
        // Before the caller knows, so that the first words are not lost.
        self.media.connect(from, to);
        if let Err(error) = self.lines.answer(&line, &sdp).await {
            // Typically someone who hangs up just as the callee answers.
            debug!(%error, "the caller could not be answered");
            self.hang_up(caller).await;
            self.hang_up(callee).await;
            return (CallEnd::failure(487, "caller hung up"), None);
        }
        self.converse(task, caller, callee).await
    }

    async fn run_placed(
        &self,
        task: &mut CallTask,
        caller: &Address,
        callee: &Address,
    ) -> (CallEnd, Option<CallQuality>) {
        let first = async {
            let phones = self.reachable_phones(caller).await?;
            self.ring(task, &phones, callee, None).await
        };
        let first = match first.await {
            Ok(party) => party,
            Err(end) => return (end, None),
        };
        let second = async {
            let phones = self.reachable_phones(callee).await?;
            self.ring(task, &phones, caller, Some(&first)).await
        };
        match second.await {
            Ok(second) => {
                self.media.connect(first.audio.id(), second.audio.id());
                self.converse(task, first, second).await
            }
            Err(end) => {
                self.hang_up(first).await;
                (end, None)
            }
        }
    }

    /// Prepare the audio of someone who calls.
    async fn welcome(&self, call: IncomingCall) -> Result<Party, MediaError> {
        let id = self.media.open(call.phone_ip, call.private).await?;
        let audio = Audio::new(id, self.media.clone());
        if let Some(sdp) = &call.sdp {
            self.media.receive_offer(id, sdp)?;
        }
        Ok(Party {
            address: call.caller,
            line: call.line,
            audio,
            on_hold: false,
        })
    }

    async fn converse(
        &self,
        task: &mut CallTask,
        caller: Party,
        callee: Party,
    ) -> (CallEnd, Option<CallQuality>) {
        let codec = self.media.codec(callee.audio.id());
        self.registry.answered(task.id, codec);
        let (end, quality) = Conversation::new(self, task, caller, callee).run().await;
        (end, quality.measured())
    }

    // ----- Tools of the other files -----

    /// Note who sits where, for the requests that come from outside the call.
    pub(super) fn seat(&self, id: Uuid, side: Side, party: Option<&Party>) {
        if let Some(mut call) = self.live.get_mut(&id) {
            call.seats[side as usize] = party.map(|party| Seat {
                user: party.address.user.clone(),
                line: party.line.clone(),
                audio: party.audio.id(),
            });
        }
    }

    /// Call in which `line` is.
    pub(super) fn call_of(&self, line: &LineId) -> Option<Uuid> {
        let sits = |seat: &Seat| seat.line == *line;
        self.live
            .iter()
            .find(|call| call.seats.iter().flatten().any(sits))
            .map(|call| *call.key())
    }

    pub(super) fn order(&self, id: Uuid, order: Order) -> Result<(), CoreError> {
        self.live
            .get(&id)
            .filter(|call| call.orders.send(order).is_ok())
            .map(|_| ())
            .ok_or(CoreError::UnknownCall(id))
    }

    /// End the line of someone, and release their audio.
    pub(super) async fn hang_up(&self, party: Party) {
        let hang_up = self.lines.hang_up(&party.line);
        if timeout(HANG_UP_GRACE, hang_up).await.is_err() {
            warn!(
                user = party.address.user,
                "a phone did not confirm the end of a call"
            );
        }
    }

    /// Same as [`Self::hang_up`], without waiting.
    pub(super) fn hang_up_soon(&self, party: Party) {
        let lines = Arc::clone(&self.lines);
        tokio::spawn(async move {
            let _ = timeout(HANG_UP_GRACE, lines.hang_up(&party.line)).await;
        });
    }
}

fn no_audio(error: MediaError) -> CallEnd {
    CallEnd::failure(488, error.to_string())
}

fn unreachable(party: &Address, end: CallEnd) -> CoreError {
    CoreError::Unreachable {
        status: end.status.unwrap_or(500),
        reason: format!("{}: {}", party.user, end.reason),
    }
}
