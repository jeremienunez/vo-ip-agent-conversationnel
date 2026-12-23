//! Transactions (RFC 3261 §17): one request and its answers.
//!
//! UDP loses messages. This layer sends them again until they are answered,
//! hides the copies received twice, and gives up when nobody answers.
//!
//! | File     | Role                                |
//! |----------|-------------------------------------|
//! | `client` | A request that we sent              |
//! | `server` | A request that we received          |
//! | `timers` | When to send again, when to give up |

mod client;
mod server;
mod timers;

use std::sync::Arc;

use dashmap::DashMap;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::message::{headers, Message, Method, Request, Response, Via};
use crate::token::random_token;
use crate::transport::{Peer, Protocol, Received, Transport};

pub use client::{ClientEvent, ClientTransaction, InviteHandle, NoAnswer};
pub use server::ServerTransaction;
pub use timers::Timers;

/// Bound on the memory that a flood of requests can take.
const MAX_SERVER_TRANSACTIONS: usize = 200_000;

/// Identifies the copies of one request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ServerKey {
    branch: String,
    sent_by: String,
    method: Method,
}

impl ServerKey {
    /// Transaction of `request`. An ACK or a CANCEL can also be looked up as
    /// the INVITE it is about.
    fn of(request: &Request, method: Method) -> Option<Self> {
        let via = request.via().ok()?;
        let branch = match via.branch() {
            Some(branch) if branch.starts_with(Via::MAGIC_COOKIE) => branch.to_string(),
            // Phones older than RFC 3261 do not identify their transactions.
            _ => format!(
                "{}|{}|{}|{}",
                request.call_id(),
                request.from().ok()?.tag().unwrap_or_default(),
                request.cseq().ok()?.number,
                request.uri,
            ),
        };
        Some(Self {
            branch,
            sent_by: format!("{}:{}", via.host, via.port.unwrap_or(5060)),
            method,
        })
    }
}

/// Our requests carry a random branch, copied in their responses.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClientKey {
    branch: String,
    method: Method,
}

/// What this layer hands over to the one below in the list of `lib.rs`.
pub enum TransactionEvent {
    /// A new request, to be answered.
    Request(Arc<ServerTransaction>),
    /// The other party received the acceptance of its INVITE.
    Ack(Request),
}

struct Shared {
    transport: Transport,
    timers: Timers,
    servers: DashMap<ServerKey, Arc<ServerTransaction>>,
    clients: DashMap<ClientKey, mpsc::UnboundedSender<Response>>,
}

/// Every exchange in progress. Cheap to clone.
#[derive(Clone)]
pub struct TransactionLayer {
    shared: Arc<Shared>,
}

impl TransactionLayer {
    pub fn new(transport: Transport, timers: Timers) -> Self {
        Self {
            shared: Arc::new(Shared {
                transport,
                timers,
                servers: DashMap::new(),
                clients: DashMap::new(),
            }),
        }
    }

    pub fn transport(&self) -> &Transport {
        &self.shared.transport
    }

    /// Take a message from the network. Returns what is new for the layer
    /// below: copies and answers to our requests stay here.
    pub async fn receive(&self, received: Received) -> Option<TransactionEvent> {
        match received.message {
            Message::Request(request) => self.receive_request(request, received.peer).await,
            Message::Response(response) => {
                self.receive_response(response);
                None
            }
        }
    }

    async fn receive_request(&self, mut request: Request, peer: Peer) -> Option<TransactionEvent> {
        note_source(&mut request, peer);
        if request.method == Method::Ack {
            let invite = ServerKey::of(&request, Method::Invite)?;
            let refused = self
                .shared
                .servers
                .get(&invite)
                .is_some_and(|transaction| transaction.acknowledge_refusal());
            return (!refused).then_some(TransactionEvent::Ack(request));
        }

        let key = ServerKey::of(&request, request.method.clone())?;
        let known = self
            .shared
            .servers
            .get(&key)
            .map(|transaction| Arc::clone(&transaction));
        if let Some(transaction) = known {
            transaction.repeat().await;
            return None;
        }
        if self.shared.servers.len() >= MAX_SERVER_TRANSACTIONS {
            warn!(%peer, "too many requests in progress, one was dropped");
            return None;
        }
        let transaction =
            ServerTransaction::new(Arc::clone(&self.shared), key.clone(), request, peer);
        self.shared.servers.insert(key, Arc::clone(&transaction));
        if transaction.request.method == Method::Invite {
            tokio::spawn(Arc::clone(&transaction).ask_to_wait());
        }
        Some(TransactionEvent::Request(transaction))
    }

    fn receive_response(&self, response: Response) {
        let key = response
            .via()
            .ok()
            .zip(response.cseq().ok())
            .and_then(|(via, cseq)| {
                Some(ClientKey {
                    branch: via.branch()?.to_string(),
                    method: cseq.method,
                })
            });
        let transaction = key.and_then(|key| {
            self.shared
                .clients
                .get(&key)
                .map(|transaction| transaction.clone())
        });
        match transaction {
            Some(transaction) => {
                let _ = transaction.send(response);
            }
            None => debug!(status = %response.status, "response to nothing, ignored"),
        }
    }

    /// The INVITE that a CANCEL is about.
    pub fn cancelled_invite(&self, cancel: &Request) -> Option<Arc<ServerTransaction>> {
        let key = ServerKey::of(cancel, Method::Invite)?;
        self.shared
            .servers
            .get(&key)
            .map(|transaction| Arc::clone(&transaction))
    }

    /// Send a request. A `Via` is added to it.
    pub fn request(&self, mut request: Request, peer: Peer) -> ClientTransaction {
        let branch = format!("{}{}", Via::MAGIC_COOKIE, random_token(8));
        let via = self.shared.transport.via(peer.protocol, &branch);
        request.headers.push_first(headers::VIA, via);
        ClientTransaction::start(Arc::clone(&self.shared), request, branch, peer)
    }

    /// Complete the ACK of an acceptance, the only request that starts no
    /// transaction.
    pub fn prepare_ack(&self, ack: &mut Request, protocol: Protocol) {
        let branch = format!("{}{}", Via::MAGIC_COOKIE, random_token(8));
        let via = self.shared.transport.via(protocol, &branch);
        ack.headers.push_first(headers::VIA, via);
    }
}

/// Write in the `Via` where the request really came from (RFC 3261 §18.2.1 and
/// RFC 3581 §4): behind a router, the phone does not know its own address.
fn note_source(request: &mut Request, peer: Peer) {
    let Ok(mut via) = request.via() else {
        return;
    };
    let ip = peer.address.ip().to_string();
    if via.params.entry("rport") == Some(None) {
        via.params
            .set("rport", Some(&peer.address.port().to_string()));
        via.params.set("received", Some(&ip));
    } else if via.host != ip {
        via.params.set("received", Some(&ip));
    }
    let hops: Vec<String> = std::iter::once(via.to_string())
        .chain(
            request
                .headers
                .list(headers::VIA)
                .skip(1)
                .map(str::to_string),
        )
        .collect();
    request.headers.set(headers::VIA, hops.join(", "));
}
