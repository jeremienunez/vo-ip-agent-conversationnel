//! What an application needs from SIP: receive requests, place calls, and
//! follow each call through its [`CallLeg`].
//!
//! | File       | Role                                                   |
//! |------------|--------------------------------------------------------|
//! | `dispatch` | Hand each request over to the call it belongs to       |
//! | `outgoing` | Place calls                                            |
//! | `leg`      | One side of a call, from the first ring to the hang-up |
//! | `transfer` | Ask a phone to call someone else, or be asked to       |
//! | `events`   | What the application is told                           |

mod dispatch;
mod events;
mod leg;
mod outgoing;
mod transfer;

use std::io;
use std::sync::Arc;

use dashmap::DashMap;
use thiserror::Error;
use tokio::sync::mpsc;
use tracing::debug;

use crate::auth::{answer_challenge, Login};
use crate::message::{headers, CSeq, NameAddr, Request, Response, SipUri, StatusCode};
use crate::token::random_token;
use crate::transaction::{NoAnswer, ServerTransaction, Timers, TransactionLayer};
use crate::transport::{Peer, Protocol, Transport, TransportConfig};

pub use events::{LegEvent, LegEvents, LegId};
pub use leg::CallLeg;
pub use outgoing::OutgoingCall;

/// Requests waiting for the application. Beyond, new ones are refused.
const BACKLOG: usize = 1024;

/// Settings of an endpoint.
#[derive(Clone)]
pub struct EndpointConfig {
    pub transport: TransportConfig,
    /// Name shown to the other parties.
    pub user_agent: String,
    /// User part of the `Contact` address, for a phone.
    pub contact_user: Option<String>,
    pub timers: Timers,
}

/// A request that the application must answer.
pub enum Incoming {
    Register(Arc<ServerTransaction>),
    /// Someone calls. The leg is waiting to be accepted or refused.
    Call(CallLeg),
}

/// Why something could not be done on a call.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LegError {
    #[error("the call is over, or not at this stage")]
    WrongPhase,
    #[error("the other party refused: {0}")]
    Refused(StatusCode),
    #[error(transparent)]
    NoAnswer(#[from] NoAnswer),
}

/// A SIP endpoint, phone or server. Cheap to clone.
#[derive(Clone)]
pub struct Endpoint {
    core: Arc<Core>,
}

/// What the legs share with their endpoint.
struct Core {
    transactions: TransactionLayer,
    legs: DashMap<LegId, CallLeg>,
    user_agent: String,
    contact_user: Option<String>,
}

impl Endpoint {
    /// Open the sockets and start answering. The requests that need a decision
    /// arrive in the returned channel, which ends when the endpoint stops.
    pub async fn start(config: EndpointConfig) -> io::Result<(Self, mpsc::Receiver<Incoming>)> {
        let (transport, mut received) = Transport::bind(config.transport).await?;
        let core = Arc::new(Core {
            transactions: TransactionLayer::new(transport, config.timers),
            legs: DashMap::new(),
            user_agent: config.user_agent,
            contact_user: config.contact_user,
        });
        let (incoming_tx, incoming_rx) = mpsc::channel(BACKLOG);
        let endpoint = Self { core };
        let dispatcher = Arc::clone(&endpoint.core);
        let transport = endpoint.transport().clone();
        tokio::spawn(async move {
            // Ends with the sockets, which `stop` closes.
            while let Some(message) = tokio::select! {
                message = received.recv() => message,
                () = transport.stopped() => None,
            } {
                if let Some(event) = dispatcher.transactions.receive(message).await {
                    dispatcher.dispatch(event, &incoming_tx).await;
                }
            }
        });
        Ok((endpoint, incoming_rx))
    }

    pub fn transport(&self) -> &Transport {
        self.core.transactions.transport()
    }

    /// Address at which this endpoint can be called over `protocol`.
    pub fn contact(&self, protocol: Protocol) -> NameAddr {
        self.core.contact(protocol)
    }

    /// Send a request outside any call and wait for its final response. The
    /// challenge of the server is answered when `login` is given.
    pub async fn request(
        &self,
        request: Request,
        peer: Peer,
        login: Option<&Login>,
    ) -> Result<Response, NoAnswer> {
        let transactions = &self.core.transactions;
        let first = transactions
            .request(request.clone(), peer)
            .final_response()
            .await?;
        let Some(authorized) = login.and_then(|login| authorize(&request, &first, login)) else {
            return Ok(first);
        };
        transactions
            .request(authorized, peer)
            .final_response()
            .await
    }

    /// Call someone. The progress is sent to `events`.
    pub fn call(&self, call: OutgoingCall, events: LegEvents) -> CallLeg {
        outgoing::start(&self.core, call, events)
    }

    /// Find the leg that another phone names in a `Replaces` header.
    pub fn find_dialog(&self, call_id: &str, local_tag: &str, remote_tag: &str) -> Option<LegId> {
        self.core
            .legs
            .get(&LegId(local_tag.to_string()))
            .filter(|leg| leg.is_dialog(call_id, local_tag, remote_tag))
            .map(|leg| leg.id().clone())
    }

    /// Leg called `id`, while its call lasts.
    pub fn leg(&self, id: &LegId) -> Option<CallLeg> {
        self.core.legs.get(id).map(|leg| leg.clone())
    }

    /// Close the sockets. The calls should have been hung up before.
    pub fn stop(&self) {
        self.transport().stop();
        self.core.legs.clear();
    }
}

impl Core {
    fn contact(&self, protocol: Protocol) -> NameAddr {
        let address = self.transactions.transport().advertised(protocol);
        let mut uri = SipUri::new(
            self.contact_user.as_deref(),
            &address.ip().to_string(),
            Some(address.port()),
        );
        if protocol != Protocol::Udp {
            let name = protocol.as_str().to_ascii_lowercase();
            uri.params.set("transport", Some(&name));
        }
        NameAddr::new(uri)
    }

    /// Prepare a request that starts a dialog or stands alone.
    fn identify(&self, request: &mut Request, from: &NameAddr, to: &NameAddr, peer: Peer) {
        let cseq = CSeq {
            number: 1,
            method: request.method.clone(),
        };
        let headers = &mut request.headers;
        headers.push(headers::MAX_FORWARDS, 70);
        headers.push(headers::FROM, from);
        headers.push(headers::TO, to);
        headers.push(headers::CALL_ID, random_token(16));
        headers.push(headers::CSEQ, cseq);
        headers.push(headers::CONTACT, self.contact(peer.protocol));
        headers.push(headers::USER_AGENT, &self.user_agent);
        headers.push(headers::ALLOW, crate::Method::ALLOWED);
    }
}

impl Endpoint {
    /// Build a request that stands alone, such as REGISTER.
    pub fn new_request(
        &self,
        method: crate::Method,
        uri: SipUri,
        from: &NameAddr,
        to: &NameAddr,
        peer: Peer,
    ) -> Request {
        let mut request = Request::new(method, uri);
        let from = from.clone().with_tag(&random_token(8));
        self.core.identify(&mut request, &from, to, peer);
        request
    }
}

/// Copy of `request` that answers the challenge found in `refusal`.
fn authorize(request: &Request, refusal: &Response, login: &Login) -> Option<Request> {
    let (challenge, proof) = match refusal.status {
        StatusCode::UNAUTHORIZED => (headers::WWW_AUTHENTICATE, headers::AUTHORIZATION),
        StatusCode::PROXY_AUTHENTICATION_REQUIRED => {
            (headers::PROXY_AUTHENTICATE, headers::PROXY_AUTHORIZATION)
        }
        _ => return None,
    };
    let answer = refusal
        .headers
        .lines(challenge)
        .find_map(|challenge| answer_challenge(challenge, login, &request.method, &request.uri));
    let Some(answer) = answer else {
        debug!("the challenge of the server cannot be answered");
        return None;
    };
    let mut request = request.clone();
    let mut cseq = request.cseq().ok()?;
    cseq.number += 1;
    request.headers.set(headers::CSEQ, cseq);
    request.headers.set(proof, answer);
    Some(request)
}
