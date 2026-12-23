use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::watch;
use tokio::time::{sleep, sleep_until, Instant};
use tracing::debug;

use super::{ServerKey, Shared};
use crate::message::{Method, Request, Response, StatusCode};
use crate::transport::{Peer, Protocol};

/// Whether the other party received the final answer to its INVITE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ack {
    Waiting,
    Received,
    Missing,
}

#[derive(Default)]
struct Sent {
    /// Last response, sent again each time the request is received again.
    last: Option<Arc<[u8]>>,
    /// Status of the final response.
    status: Option<StatusCode>,
}

/// A request received, and the answers given to it.
pub struct ServerTransaction {
    shared: Arc<Shared>,
    key: ServerKey,
    /// The request, completed with the address it came from.
    pub request: Request,
    /// Who sent it.
    pub peer: Peer,
    reply_to: Peer,
    sent: Mutex<Sent>,
    ack: watch::Sender<Ack>,
}

impl ServerTransaction {
    pub(super) fn new(
        shared: Arc<Shared>,
        key: ServerKey,
        request: Request,
        peer: Peer,
    ) -> Arc<Self> {
        Arc::new(Self {
            shared,
            key,
            reply_to: reply_address(&request, peer),
            request,
            peer,
            sent: Mutex::default(),
            ack: watch::Sender::new(Ack::Waiting),
        })
    }

    /// Answer with a status and nothing else.
    pub async fn reply(self: &Arc<Self>, status: StatusCode) {
        self.respond(self.request.response(status)).await;
    }

    /// The sender proved who they are: their next messages are always read.
    pub fn welcome_sender(&self) {
        self.shared.transport.welcome(self.peer);
    }

    /// Answer once and forget the request. If the answer is lost, the other
    /// party sends its request again, and gets another one.
    ///
    /// This is for those who did not prove who they are (RFC 3261 §26.3.2.4):
    /// an answer that is remembered takes memory, and one that is repeated
    /// lets them drown someone else in answers, by forging their address.
    pub async fn dismiss(self: &Arc<Self>, response: Response) {
        let told_to_wait = self.sent.lock().last.is_some();
        if told_to_wait {
            // They do not send their request again any more.
            return self.respond(response).await;
        }
        self.sent.lock().status = Some(response.status);
        self.shared.servers.remove(&self.key);
        self.send(&response.to_bytes().into()).await;
    }

    /// Send a response. Only the first final one counts.
    pub async fn respond(self: &Arc<Self>, response: Response) {
        let data: Arc<[u8]> = response.to_bytes().into();
        {
            let mut sent = self.sent.lock();
            if sent.status.is_some() {
                debug!(status = %response.status, "request already answered");
                return;
            }
            sent.last = Some(Arc::clone(&data));
            if !response.status.is_provisional() {
                sent.status = Some(response.status);
            }
        }
        self.send(&data).await;
        if !response.status.is_provisional() {
            tokio::spawn(Arc::clone(self).conclude(response.status, data));
        }
    }

    /// Tell the other party to wait, unless it is answered quickly: it repeats
    /// an INVITE until then (RFC 3261 §17.2.1).
    pub(super) async fn ask_to_wait(self: Arc<Self>) {
        sleep(self.shared.timers.patience()).await;
        let answered = {
            let sent = self.sent.lock();
            sent.last.is_some() || sent.status.is_some()
        };
        if !answered {
            self.reply(StatusCode::TRYING).await;
        }
    }

    /// Send the last response again.
    pub(super) async fn repeat(&self) {
        let last = self.sent.lock().last.clone();
        if let Some(data) = last {
            self.send(&data).await;
        }
    }

    /// Note the ACK of a refusal. Returns `false` when the INVITE was
    /// accepted: this ACK then belongs to the dialog.
    pub(super) fn acknowledge_refusal(&self) -> bool {
        let refused = self
            .sent
            .lock()
            .status
            .is_some_and(|status| !status.is_success());
        if refused {
            self.ack.send_replace(Ack::Received);
        }
        refused
    }

    /// Note the ACK of an acceptance.
    pub fn acknowledge(&self) {
        self.ack.send_replace(Ack::Received);
    }

    /// Wait until the other party acknowledges the final answer. Returns
    /// `false` when it never did.
    pub async fn acknowledged(&self) -> bool {
        let mut ack = self.ack.subscribe();
        let result = ack
            .wait_for(|ack| *ack != Ack::Waiting)
            .await
            .is_ok_and(|ack| *ack == Ack::Received);
        result
    }

    /// Keep the final response as long as copies of the request can arrive.
    async fn conclude(self: Arc<Self>, status: StatusCode, data: Arc<[u8]>) {
        let give_up = Instant::now() + self.shared.timers.give_up();
        let reliable = self.reply_to.protocol.is_reliable();
        if self.request.method == Method::Invite {
            // An acceptance crosses proxies that may lose it, even over TCP.
            let received = self.repeat_until_ack(&data, status.is_success() || !reliable, give_up);
            if received.await && status.is_success() {
                sleep_until(give_up).await;
            } else if !reliable {
                sleep(self.shared.timers.t4).await;
            }
        } else if !reliable {
            sleep_until(give_up).await;
        }
        self.shared.servers.remove(&self.key);
    }

    async fn repeat_until_ack(&self, data: &Arc<[u8]>, repeat: bool, give_up: Instant) -> bool {
        let timers = &self.shared.timers;
        let mut interval = timers.t1;
        let acknowledged = self.acknowledged();
        tokio::pin!(acknowledged);
        loop {
            tokio::select! {
                received = &mut acknowledged => return received,
                () = sleep(interval), if repeat => {
                    self.send(data).await;
                    interval = (interval * 2).min(timers.t2);
                }
                () = sleep_until(give_up) => {
                    self.ack.send_replace(Ack::Missing);
                    return false;
                }
            }
        }
    }

    async fn send(&self, data: &Arc<[u8]>) {
        if let Err(error) = self.shared.transport.reply(self.reply_to, data).await {
            debug!(peer = %self.reply_to, %error, "response not sent");
        }
    }
}

/// Where the responses go (RFC 3261 §18.2.2, RFC 3581 §4): to the source of the
/// request, unless a UDP phone listens on another port and says so.
fn reply_address(request: &Request, peer: Peer) -> Peer {
    let mut reply_to = peer;
    if let (Protocol::Udp, Ok(via)) = (peer.protocol, request.via()) {
        if !via.params.contains("rport") {
            reply_to.address.set_port(via.port.unwrap_or(5060));
        }
    }
    reply_to
}
