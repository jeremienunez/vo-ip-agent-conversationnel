use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::{sleep, sleep_until, Instant};
use tracing::debug;

use super::{ClientKey, Shared};
use crate::message::{headers, CSeq, Method, Request, Response};
use crate::transport::Peer;

/// A phone cannot ring longer than this, whatever the caller wants.
const MAX_RINGING: Duration = Duration::from_secs(600);

/// Nobody answered a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoAnswer {
    #[error("no answer")]
    Timeout,
    #[error("the address cannot be reached")]
    Unreachable,
}

/// Progress of a request.
#[derive(Debug)]
pub enum ClientEvent {
    Response(Box<Response>),
    Failed(NoAnswer),
}

/// ACK of an acceptance, sent again each time the acceptance is.
type AckSlot = Arc<Mutex<Option<Arc<[u8]>>>>;

/// A request we sent.
pub struct ClientTransaction {
    /// The request as it left, `Via` included.
    pub request: Request,
    pub peer: Peer,
    shared: Arc<Shared>,
    events: mpsc::UnboundedReceiver<ClientEvent>,
    left: Option<oneshot::Receiver<()>>,
    ack: AckSlot,
    cancelled: Arc<Notify>,
}

/// Lets an INVITE be cancelled while someone else waits for its answer.
#[derive(Clone)]
pub struct InviteHandle {
    request: Request,
    peer: Peer,
    shared: Arc<Shared>,
    cancelled: Arc<Notify>,
}

impl ClientTransaction {
    pub(super) fn start(shared: Arc<Shared>, request: Request, branch: String, peer: Peer) -> Self {
        let key = ClientKey {
            branch,
            method: request.method.clone(),
        };
        let (responses_tx, responses) = mpsc::unbounded_channel();
        let (events_tx, events) = mpsc::unbounded_channel();
        let (left_tx, left) = oneshot::channel();
        shared.clients.insert(key.clone(), responses_tx);
        let ack = AckSlot::default();
        let cancelled = Arc::new(Notify::new());
        let exchange = Exchange {
            shared: Arc::clone(&shared),
            data: request.to_bytes().into(),
            request: request.clone(),
            peer,
            responses,
            events: events_tx,
            ack: Arc::clone(&ack),
            cancelled: Arc::clone(&cancelled),
        };
        tokio::spawn(async move {
            let shared = Arc::clone(&exchange.shared);
            exchange.run(left_tx).await;
            shared.clients.remove(&key);
        });
        Self {
            request,
            peer,
            shared,
            events,
            left: Some(left),
            ack,
            cancelled,
        }
    }

    /// Wait until the request left for the first time, or could not. What is
    /// sent afterwards leaves after it.
    pub async fn left(&mut self) {
        if let Some(left) = self.left.take() {
            let _ = left.await;
        }
    }

    /// Next response, or the reason why none will come.
    pub async fn next(&mut self) -> ClientEvent {
        self.events
            .recv()
            .await
            .unwrap_or(ClientEvent::Failed(NoAnswer::Timeout))
    }

    /// Wait for the final response.
    pub async fn final_response(mut self) -> Result<Response, NoAnswer> {
        loop {
            match self.next().await {
                ClientEvent::Response(response) if response.status.is_provisional() => {}
                ClientEvent::Response(response) => return Ok(*response),
                ClientEvent::Failed(error) => return Err(error),
            }
        }
    }

    /// Acknowledge the acceptance of an INVITE with a complete `ack`.
    pub async fn acknowledge(&self, ack: &Request) {
        let data: Arc<[u8]> = ack.to_bytes().into();
        *self.ack.lock() = Some(Arc::clone(&data));
        send(&self.shared, self.peer, &data).await;
    }

    pub fn handle(&self) -> InviteHandle {
        InviteHandle {
            request: self.request.clone(),
            peer: self.peer,
            shared: Arc::clone(&self.shared),
            cancelled: Arc::clone(&self.cancelled),
        }
    }
}

impl InviteHandle {
    /// Ask the other party to stop ringing (RFC 3261 §9.1). Only allowed once
    /// it gave a first sign of life.
    pub fn cancel(&self) {
        let cancel = related_request(&self.request, Method::Cancel);
        let Some(branch) = branch_of(&cancel) else {
            return;
        };
        // It lives by itself: the answer that matters is the one to the INVITE.
        ClientTransaction::start(Arc::clone(&self.shared), cancel, branch, self.peer);
        self.cancelled.notify_one();
    }
}

/// The task that carries a request to its end.
struct Exchange {
    shared: Arc<Shared>,
    request: Request,
    data: Arc<[u8]>,
    peer: Peer,
    responses: mpsc::UnboundedReceiver<Response>,
    events: mpsc::UnboundedSender<ClientEvent>,
    ack: AckSlot,
    cancelled: Arc<Notify>,
}

impl Exchange {
    async fn run(mut self, left: oneshot::Sender<()>) {
        let sent = self.shared.transport.send(self.peer, &self.data).await;
        let _ = left.send(());
        if let Err(error) = sent {
            debug!(peer = %self.peer, %error, "request not sent");
            let _ = self.events.send(ClientEvent::Failed(NoAnswer::Unreachable));
            return;
        }
        let Some(response) = self.wait_for_final().await else {
            let _ = self.events.send(ClientEvent::Failed(NoAnswer::Timeout));
            return;
        };
        if self.request.method == Method::Invite {
            self.conclude_invite(response).await;
        } else {
            let _ = self.events.send(ClientEvent::Response(Box::new(response)));
            if !self.peer.protocol.is_reliable() {
                sleep(self.shared.timers.t4).await;
            }
        }
    }

    /// Repeat the request until it is answered.
    async fn wait_for_final(&mut self) -> Option<Response> {
        let timers = self.shared.timers;
        let invite = self.request.method == Method::Invite;
        let mut give_up = Instant::now() + timers.give_up();
        let mut repeat = !self.peer.protocol.is_reliable();
        let mut interval = timers.t1;
        let mut next = Instant::now() + interval;
        loop {
            tokio::select! {
                response = self.responses.recv() => {
                    let response = response?;
                    if !response.status.is_provisional() {
                        return Some(response);
                    }
                    if invite {
                        // The phone rings: only a person can answer now.
                        repeat = false;
                        give_up = give_up.max(Instant::now() + MAX_RINGING);
                    } else {
                        interval = timers.t2;
                    }
                    let _ = self.events.send(ClientEvent::Response(Box::new(response)));
                }
                () = sleep_until(next), if repeat => {
                    send(&self.shared, self.peer, &self.data).await;
                    interval = if invite {
                        interval * 2
                    } else {
                        (interval * 2).min(timers.t2)
                    };
                    next = Instant::now() + interval;
                }
                () = self.cancelled.notified() => give_up = Instant::now() + timers.give_up(),
                () = sleep_until(give_up) => return None,
            }
        }
    }

    /// Acknowledge the final response, and each of its copies.
    async fn conclude_invite(mut self, response: Response) {
        let accepted = response.status.is_success();
        if !accepted {
            let mut ack = related_request(&self.request, Method::Ack);
            if let Some(to) = response.headers.get(headers::TO) {
                ack.headers.set(headers::TO, to);
            }
            let data: Arc<[u8]> = ack.to_bytes().into();
            *self.ack.lock() = Some(Arc::clone(&data));
            send(&self.shared, self.peer, &data).await;
        }
        let _ = self.events.send(ClientEvent::Response(Box::new(response)));
        if !accepted && self.peer.protocol.is_reliable() {
            return;
        }
        let end = Instant::now() + self.shared.timers.give_up();
        loop {
            tokio::select! {
                response = self.responses.recv() => {
                    if response.is_none_or(|copy| copy.status.is_provisional()) {
                        continue;
                    }
                    let ack = self.ack.lock().clone();
                    if let Some(ack) = ack {
                        send(&self.shared, self.peer, &ack).await;
                    }
                }
                () = sleep_until(end) => return,
            }
        }
    }
}

async fn send(shared: &Shared, peer: Peer, data: &Arc<[u8]>) {
    if let Err(error) = shared.transport.send(peer, data).await {
        debug!(%peer, %error, "message not sent");
    }
}

/// ACK or CANCEL of an INVITE: same identifiers, another method (RFC 3261
/// §9.1 and §17.1.1.3).
fn related_request(invite: &Request, method: Method) -> Request {
    let mut request = Request::new(method.clone(), invite.uri.clone());
    if let Some(via) = invite.headers.list(headers::VIA).next() {
        request.headers.push(headers::VIA, via);
    }
    request.headers.push(headers::MAX_FORWARDS, 70);
    for name in [headers::FROM, headers::TO, headers::CALL_ID, headers::ROUTE] {
        for value in invite.headers.lines(name) {
            request.headers.push(name, value);
        }
    }
    let number = invite.cseq().map_or(1, |cseq| cseq.number);
    request.headers.push(headers::CSEQ, CSeq { number, method });
    request
}

fn branch_of(request: &Request) -> Option<String> {
    request.via().ok()?.branch().map(str::to_string)
}
