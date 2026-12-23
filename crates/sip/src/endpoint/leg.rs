//! One side of a call, from the first ring to the hang-up.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rand::Rng;
use tokio::time::sleep;
use tracing::debug;

use super::events::{LegEvent, LegEvents, LegId, Listener};
use super::{Core, LegError};
use crate::dialog::Dialog;
use crate::message::{headers, Method, NameAddr, Request, Response, StatusCode};
use crate::token::random_token;
use crate::transaction::{
    ClientEvent, ClientTransaction, InviteHandle, NoAnswer, ServerTransaction,
};
use crate::transport::Peer;

const SDP: &str = "application/sdp";
/// Attempts to change the media when both sides try at the same time.
const OFFER_ATTEMPTS: u32 = 4;

/// A leg of a call. Cheap to clone.
#[derive(Clone)]
pub struct CallLeg {
    inner: Arc<Inner>,
}

struct Inner {
    id: LegId,
    core: Arc<Core>,
    /// Where the other party was last heard from.
    peer: Mutex<Peer>,
    phase: Mutex<Phase>,
    listener: Mutex<Listener>,
    /// Held while a request leaves: the other party refuses those that do not
    /// arrive in the order of their numbers.
    sending: tokio::sync::Mutex<()>,
    /// Held while we change the media: one change at a time.
    offering: tokio::sync::Mutex<()>,
    /// Whether the other party must answer our change before asking for one.
    offer_pending: AtomicBool,
    /// Change asked by the other party and not answered yet.
    offer_received: Mutex<Option<Arc<ServerTransaction>>>,
}

pub(super) enum Phase {
    /// They call us, and wait for our answer.
    Received(Arc<ServerTransaction>),
    /// We call them. The handle appears with the first sign of life.
    Calling {
        handle: Option<Box<InviteHandle>>,
        cancelled: bool,
    },
    Talking {
        dialog: Box<Dialog>,
        /// INVITE we accepted, until its ACK arrives.
        accepted: Option<Arc<ServerTransaction>>,
    },
    Over,
}

impl CallLeg {
    pub(super) fn received(core: Arc<Core>, invite: Arc<ServerTransaction>) -> Self {
        let peer = invite.peer;
        Self::new(
            core,
            peer,
            Phase::Received(invite),
            Listener::Nobody(Vec::new()),
        )
    }

    pub(super) fn calling(core: Arc<Core>, peer: Peer, events: LegEvents) -> Self {
        let phase = Phase::Calling {
            handle: None,
            cancelled: false,
        };
        Self::new(core, peer, phase, Listener::Attached(events))
    }

    fn new(core: Arc<Core>, peer: Peer, phase: Phase, listener: Listener) -> Self {
        Self {
            inner: Arc::new(Inner {
                // Also used as our tag: guessing it would allow to hang up.
                id: LegId(random_token(16)),
                core,
                peer: Mutex::new(peer),
                phase: Mutex::new(phase),
                listener: Mutex::new(listener),
                sending: tokio::sync::Mutex::new(()),
                offering: tokio::sync::Mutex::new(()),
                offer_pending: AtomicBool::new(false),
                offer_received: Mutex::new(None),
            }),
        }
    }

    pub fn id(&self) -> &LegId {
        &self.inner.id
    }

    pub fn peer(&self) -> Peer {
        *self.inner.peer.lock()
    }

    /// Request that started the leg, while it waits for our answer.
    pub fn invite(&self) -> Option<Request> {
        match &*self.inner.phase.lock() {
            Phase::Received(invite) => Some(invite.request.clone()),
            _ => None,
        }
    }

    /// Send the events to `events` from now on, including those already missed.
    pub fn listen(&self, events: LegEvents) {
        self.inner.listener.lock().attach(self.id(), events);
    }

    // ----- Answering a call -----

    /// Tell the caller that the phone rings.
    pub async fn ring(&self) -> Result<(), LegError> {
        let invite = self.waiting_invite()?;
        let ringing = self.complete(invite.request.response(StatusCode::RINGING));
        invite.respond(ringing).await;
        Ok(())
    }

    /// Answer the call with this session description. The caller is no longer a
    /// stranger: their next messages are always read.
    pub async fn accept(&self, sdp: &str) -> Result<(), LegError> {
        let invite = {
            let mut phase = self.inner.phase.lock();
            let Phase::Received(invite) = &*phase else {
                return Err(LegError::WrongPhase);
            };
            let invite = Arc::clone(invite);
            let dialog = Dialog::from_received(&invite.request, &self.inner.id.0)
                .ok_or(LegError::WrongPhase)?;
            *phase = Phase::Talking {
                dialog: Box::new(dialog),
                accepted: Some(Arc::clone(&invite)),
            };
            invite
        };
        invite.welcome_sender();
        let mut response = self
            .complete(invite.request.response(StatusCode::OK))
            .with_body(SDP, sdp);
        for route in invite.request.headers.lines(headers::RECORD_ROUTE) {
            response.headers.push(headers::RECORD_ROUTE, route);
        }
        invite.respond(response).await;

        self.expect_ack(invite);
        Ok(())
    }

    /// Give up on a party that does not acknowledge our answer.
    fn expect_ack(&self, invite: Arc<ServerTransaction>) {
        let leg = self.clone();
        tokio::spawn(async move {
            if !invite.acknowledged().await {
                leg.lose("did not acknowledge the answer").await;
            }
        });
    }

    /// Refuse the call.
    pub async fn reject(&self, status: StatusCode) {
        if let Some(invite) = self.finish_received() {
            invite.respond(self.refusal(&invite, status)).await;
        }
    }

    /// Refuse the call of someone who did not prove who they are, and remember
    /// nothing of it. The header says more, such as a challenge.
    pub async fn dismiss(&self, status: StatusCode, header: Option<(&'static str, String)>) {
        let Some(invite) = self.finish_received() else {
            return;
        };
        let mut response = self.refusal(&invite, status);
        if let Some((name, value)) = header {
            response.headers.push(name, value);
        }
        invite.dismiss(response).await;
    }

    fn refusal(&self, invite: &ServerTransaction, status: StatusCode) -> Response {
        let response = invite.request.response(status);
        response.with_to_tag(&self.inner.id.0)
    }

    // ----- During the call -----

    /// Propose another session description, and return the one of the other
    /// party. Refused when they propose one themselves: theirs comes first.
    pub async fn offer(&self, sdp: &str) -> Result<Option<String>, LegError> {
        const BUSY: LegError = LegError::Refused(StatusCode::REQUEST_PENDING);
        let _guard = self.inner.offering.lock().await;
        for attempt in 1..=OFFER_ATTEMPTS {
            if self.inner.offer_received.lock().is_some() {
                break;
            }
            self.inner.offer_pending.store(true, Ordering::SeqCst);
            let result = self.offer_once(sdp).await;
            self.inner.offer_pending.store(false, Ordering::SeqCst);
            if result != Err(BUSY) {
                return result;
            }
            if attempt < OFFER_ATTEMPTS {
                // Both sides changed the media at once: let one of them finish
                // (RFC 3261 §14.1).
                let delay = rand::thread_rng().gen_range(100..1500);
                sleep(Duration::from_millis(delay)).await;
            }
        }
        Err(BUSY)
    }

    async fn offer_once(&self, sdp: &str) -> Result<Option<String>, LegError> {
        let mut transaction = self
            .send(Method::Invite, |mut invite| {
                invite.headers.push(headers::CONTACT, self.contact());
                invite.with_body(SDP, sdp)
            })
            .await?;
        let number = transaction.request.cseq().map_or(0, |cseq| cseq.number);
        let response = loop {
            match transaction.next().await {
                ClientEvent::Response(response) if response.status.is_provisional() => {}
                ClientEvent::Response(response) => break response,
                ClientEvent::Failed(error) => {
                    self.lose("does not answer any more").await;
                    return Err(error.into());
                }
            }
        };
        match response.status {
            status if status.is_success() => {
                let mut ack = self.with_dialog(|dialog| {
                    dialog.set_remote_target(&response);
                    dialog.ack(number)
                })?;
                self.inner
                    .core
                    .transactions
                    .prepare_ack(&mut ack, transaction.peer.protocol);
                transaction.acknowledge(&ack).await;
                Ok(response.sdp())
            }
            status => {
                if matches!(
                    status,
                    StatusCode::NO_SUCH_CALL | StatusCode::REQUEST_TIMEOUT
                ) {
                    self.lose("does not know the call any more").await;
                }
                Err(LegError::Refused(status))
            }
        }
    }

    /// Answer a [`LegEvent::Offer`], with a session description or a refusal
    /// that leaves the call as it was.
    pub async fn answer_offer(&self, answer: Result<String, StatusCode>) {
        let Some(request) = self.inner.offer_received.lock().take() else {
            return;
        };
        let sdp = match answer {
            Ok(sdp) => sdp,
            Err(status) => return request.reply(status).await,
        };
        let response = self
            .complete(request.request.response(StatusCode::OK))
            .with_body(SDP, sdp);
        if request.request.method == Method::Invite {
            if let Phase::Talking { accepted, .. } = &mut *self.inner.phase.lock() {
                *accepted = Some(Arc::clone(&request));
            }
            request.respond(response).await;
            self.expect_ack(request);
        } else {
            request.respond(response).await;
        }
    }

    /// Send a message during the call.
    pub async fn send_info(&self, content_type: &str, body: Vec<u8>) -> Result<(), LegError> {
        self.exchange(Method::Info, |info| info.with_body(content_type, body))
            .await
    }

    /// Send a request of the dialog, finished by `complete`, and expect a
    /// success.
    pub(super) async fn exchange(
        &self,
        method: Method,
        complete: impl FnOnce(Request) -> Request,
    ) -> Result<(), LegError> {
        let transaction = self.send(method, complete).await?;
        let response = transaction.final_response().await?;
        if response.status.is_success() {
            Ok(())
        } else {
            Err(LegError::Refused(response.status))
        }
    }

    // ----- The end -----

    /// End the leg, whatever its phase, and wait until the other party knows.
    pub async fn hang_up(&self) {
        let leg = self.clone();
        // In its own task: it goes to its end even if nobody waits for it.
        let _ = tokio::spawn(async move { leg.leave().await }).await;
    }

    async fn leave(&self) {
        enum Farewell {
            Refuse,
            Cancel(Option<Box<InviteHandle>>),
            Bye(Request),
            Nothing,
        }
        // They may not know yet that we answered (RFC 3261 §15).
        let accepted = match &*self.inner.phase.lock() {
            Phase::Talking { accepted, .. } => accepted.clone(),
            _ => None,
        };
        if let Some(accepted) = accepted {
            accepted.acknowledged().await;
        }
        let turn = self.inner.sending.lock().await;
        let farewell = {
            let mut phase = self.inner.phase.lock();
            match &mut *phase {
                Phase::Received(_) => Farewell::Refuse,
                Phase::Calling { handle, cancelled } if !*cancelled => {
                    *cancelled = true;
                    Farewell::Cancel(handle.clone())
                }
                Phase::Talking { dialog, .. } => {
                    let bye = dialog.request(Method::Bye);
                    *phase = Phase::Over;
                    Farewell::Bye(bye)
                }
                Phase::Calling { .. } | Phase::Over => Farewell::Nothing,
            }
        };
        match farewell {
            Farewell::Refuse => self.reject(StatusCode::TEMPORARILY_UNAVAILABLE).await,
            // The task that waits for the answer sees the end of the leg.
            Farewell::Cancel(Some(handle)) => handle.cancel(),
            Farewell::Bye(bye) => {
                self.forget();
                let mut transaction = self.start(bye);
                transaction.left().await;
                drop(turn);
                if let Err(error) = transaction.final_response().await {
                    debug!(%error, "hang-up not confirmed");
                }
            }
            Farewell::Cancel(None) | Farewell::Nothing => {}
        }
    }

    /// The other party disappeared without a word.
    async fn lose(&self, reason: &str) {
        let was_talking = matches!(&*self.inner.phase.lock(), Phase::Talking { .. });
        if was_talking {
            debug!(leg = %self.id(), reason, "leg lost");
            self.notify(LegEvent::Ended {
                status: None,
                reason: reason.to_string(),
            });
            self.hang_up().await;
        }
    }

    // ----- Messages of the other party -----

    /// Take a request received in the dialog.
    pub(super) async fn receive(&self, transaction: Arc<ServerTransaction>) {
        let known = self.with_dialog(|dialog| dialog.accept(&transaction.request));
        match known {
            // The phone may have changed network, or opened a new connection.
            Ok(true) => *self.inner.peer.lock() = transaction.peer,
            Ok(false) => return transaction.reply(StatusCode::SERVER_ERROR).await,
            Err(_) => return transaction.reply(StatusCode::NO_SUCH_CALL).await,
        }
        match transaction.request.method {
            Method::Bye => {
                self.finish_talking();
                transaction.reply(StatusCode::OK).await;
                self.notify(LegEvent::Ended {
                    status: None,
                    reason: "hung up".into(),
                });
            }
            Method::Invite => self.receive_offer(transaction).await,
            Method::Update => {
                // It can also be a mere sign of life, without description.
                if transaction.request.sdp().is_some() {
                    self.receive_offer(transaction).await;
                } else {
                    let response = self.complete(transaction.request.response(StatusCode::OK));
                    transaction.respond(response).await;
                }
            }
            Method::Info => {
                let request = &transaction.request;
                let content_type = request.headers.get(headers::CONTENT_TYPE);
                if let Some(content_type) = content_type.filter(|_| !request.body.is_empty()) {
                    self.notify(LegEvent::Info {
                        content_type: content_type.to_string(),
                        body: request.body.clone(),
                    });
                }
                transaction.reply(StatusCode::OK).await;
            }
            Method::Refer => self.receive_refer(transaction).await,
            Method::Notify => self.receive_notify(transaction).await,
            _ => {
                let refusal = transaction
                    .request
                    .response(StatusCode::METHOD_NOT_ALLOWED)
                    .with_header(headers::ALLOW, Method::ALLOWED);
                transaction.respond(refusal).await;
            }
        }
    }

    /// They hung up. If they did not acknowledge our answer, it is too late.
    fn finish_talking(&self) {
        let phase = std::mem::replace(&mut *self.inner.phase.lock(), Phase::Over);
        self.forget();
        if let Phase::Talking {
            accepted: Some(accepted),
            ..
        } = phase
        {
            accepted.acknowledge();
        }
    }

    async fn receive_offer(&self, transaction: Arc<ServerTransaction>) {
        let accepted = {
            let mut waiting = self.inner.offer_received.lock();
            let free = waiting.is_none() && !self.inner.offer_pending.load(Ordering::SeqCst);
            if free {
                *waiting = Some(Arc::clone(&transaction));
            }
            free
        };
        if accepted {
            self.notify(LegEvent::Offer {
                sdp: transaction.request.sdp(),
            });
        } else {
            transaction.reply(StatusCode::REQUEST_PENDING).await;
        }
    }

    pub(super) fn receive_ack(&self, ack: &Request) {
        let accepted = match &mut *self.inner.phase.lock() {
            Phase::Talking { accepted, .. } => accepted.take(),
            _ => None,
        };
        let Some(accepted) = accepted else {
            return;
        };
        accepted.acknowledge();
        // When the INVITE had no description, the answer is in the ACK.
        if accepted.request.sdp().is_none() {
            if let Some(sdp) = ack.sdp() {
                self.notify(LegEvent::AnswerReceived { sdp });
            }
        }
    }

    /// The caller gave up before our answer.
    pub(super) async fn receive_cancel(&self) {
        let Some(invite) = self.finish_received() else {
            return;
        };
        let refusal = self.refusal(&invite, StatusCode::REQUEST_TERMINATED);
        invite.respond(refusal).await;
        self.notify(LegEvent::Ended {
            status: Some(StatusCode::REQUEST_TERMINATED),
            reason: "cancelled".into(),
        });
    }

    // ----- Progress of our own call, see `outgoing` -----

    /// Note the first sign of life of the phone we call. Returns the handle
    /// back when the call was given up in the meantime.
    pub(super) fn note_progress(&self, new: InviteHandle) {
        let cancel = match &mut *self.inner.phase.lock() {
            Phase::Calling { handle, cancelled } if handle.is_none() => {
                *handle = Some(Box::new(new.clone()));
                *cancelled
            }
            _ => false,
        };
        if cancel {
            new.cancel();
        }
    }

    /// The call is placed again, with a proof of our identity. Only the new
    /// request can be cancelled from now on.
    pub(super) fn start_again(&self) {
        if let Phase::Calling { handle, .. } = &mut *self.inner.phase.lock() {
            *handle = None;
        }
    }

    /// Whether nobody is interested in this call any more.
    pub(super) fn is_cancelled(&self) -> bool {
        matches!(
            &*self.inner.phase.lock(),
            Phase::Calling {
                cancelled: true,
                ..
            }
        )
    }

    /// The call was answered, which `acknowledge` confirms: nothing else leaves
    /// before. Returns `false` if it had been given up: the dialog then only
    /// serves to hang up.
    pub(super) async fn establish<F: Future<Output = ()>>(
        &self,
        dialog: Dialog,
        sdp: Option<String>,
        acknowledge: impl FnOnce() -> F,
    ) -> bool {
        let _turn = self.inner.sending.lock().await;
        let wanted = {
            let mut phase = self.inner.phase.lock();
            let wanted = matches!(
                &*phase,
                Phase::Calling {
                    cancelled: false,
                    ..
                }
            );
            *phase = Phase::Talking {
                dialog: Box::new(dialog),
                accepted: None,
            };
            wanted
        };
        if wanted {
            self.notify(LegEvent::Answered { sdp });
        }
        acknowledge().await;
        wanted
    }

    /// The call failed, or its cancellation was confirmed.
    pub(super) fn fail(&self, status: StatusCode, reason: &str) {
        *self.inner.phase.lock() = Phase::Over;
        self.forget();
        self.notify(LegEvent::Ended {
            status: Some(status),
            reason: reason.to_string(),
        });
    }

    // ----- Helpers -----

    pub(super) fn notify(&self, event: LegEvent) {
        self.inner.listener.lock().notify(self.id(), event);
    }

    pub(super) fn contact(&self) -> NameAddr {
        self.inner.core.contact(self.peer().protocol)
    }

    fn with_dialog<T>(&self, action: impl FnOnce(&mut Dialog) -> T) -> Result<T, LegError> {
        match &mut *self.inner.phase.lock() {
            Phase::Talking { dialog, .. } => Ok(action(dialog)),
            _ => Err(LegError::WrongPhase),
        }
    }

    /// Whether `request` comes from the other side of this leg.
    pub(super) fn owns(&self, request: &Request) -> bool {
        self.with_dialog(|dialog| dialog.owns(request))
            .unwrap_or(false)
    }

    pub(super) fn is_dialog(&self, call_id: &str, local_tag: &str, remote_tag: &str) -> bool {
        self.with_dialog(|dialog| dialog.identifiers() == (call_id, local_tag, remote_tag))
            .unwrap_or(false)
    }

    /// How another phone would name this call in a `Replaces` header:
    /// `Call-ID`, our tag, their tag.
    pub fn dialog_identifiers(&self) -> Option<(String, String, String)> {
        self.with_dialog(|dialog| {
            let (call_id, local, remote) = dialog.identifiers();
            (call_id.into(), local.into(), remote.into())
        })
        .ok()
    }

    pub(super) fn waits_on(&self, invite: &Arc<ServerTransaction>) -> bool {
        matches!(&*self.inner.phase.lock(), Phase::Received(waiting) if Arc::ptr_eq(waiting, invite))
    }

    fn waiting_invite(&self) -> Result<Arc<ServerTransaction>, LegError> {
        match &*self.inner.phase.lock() {
            Phase::Received(invite) => Ok(Arc::clone(invite)),
            _ => Err(LegError::WrongPhase),
        }
    }

    /// End a leg that was waiting for our answer.
    fn finish_received(&self) -> Option<Arc<ServerTransaction>> {
        let mut phase = self.inner.phase.lock();
        let Phase::Received(invite) = &*phase else {
            return None;
        };
        let invite = Arc::clone(invite);
        *phase = Phase::Over;
        drop(phase);
        self.forget();
        Some(invite)
    }

    /// Send a request of the dialog, finished by `complete`. The next one is
    /// only numbered once this one left.
    async fn send(
        &self,
        method: Method,
        complete: impl FnOnce(Request) -> Request,
    ) -> Result<ClientTransaction, LegError> {
        let _turn = self.inner.sending.lock().await;
        let request = self.with_dialog(|dialog| dialog.request(method))?;
        let mut transaction = self.start(complete(request));
        transaction.left().await;
        Ok(transaction)
    }

    fn start(&self, request: Request) -> ClientTransaction {
        self.inner.core.transactions.request(request, self.peer())
    }

    fn forget(&self) {
        self.inner.core.legs.remove(self.id());
    }

    /// Add what a response inside a dialog must carry.
    fn complete(&self, response: Response) -> Response {
        response
            .with_to_tag(&self.inner.id.0)
            .with_header(headers::CONTACT, self.contact())
            .with_header(headers::ALLOW, Method::ALLOWED)
            .with_header(headers::USER_AGENT, &self.inner.core.user_agent)
    }
}

/// Status to report when a phone did not answer at all.
pub(super) fn status_of(error: NoAnswer) -> StatusCode {
    match error {
        NoAnswer::Timeout => StatusCode::REQUEST_TIMEOUT,
        NoAnswer::Unreachable => StatusCode::SERVICE_UNAVAILABLE,
    }
}
