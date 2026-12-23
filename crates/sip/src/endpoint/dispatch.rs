//! Hands each request over to the call it belongs to, and answers by itself
//! those that need no decision.

use std::sync::Arc;

use tokio::sync::mpsc;
use tracing::warn;

use super::events::LegId;
use super::{CallLeg, Core, Incoming};
use crate::message::{headers, Method, Request, Response, StatusCode};
use crate::transaction::{ServerTransaction, TransactionEvent};

impl Core {
    pub(super) async fn dispatch(
        self: &Arc<Self>,
        event: TransactionEvent,
        incoming: &mpsc::Sender<Incoming>,
    ) {
        let transaction = match event {
            TransactionEvent::Request(transaction) => transaction,
            TransactionEvent::Ack(ack) => {
                if let Some(leg) = self.leg_of(&ack) {
                    leg.receive_ack(&ack);
                }
                return;
            }
        };
        if let Some(refusal) = unsupported(&transaction.request) {
            return transaction.dismiss(refusal).await;
        }
        let in_dialog = transaction.request.to().is_ok_and(|to| to.tag().is_some());
        match transaction.request.method {
            Method::Options => transaction.dismiss(self.capabilities(&transaction)).await,
            Method::Cancel => self.cancel(&transaction).await,
            _ if in_dialog => match self.leg_of(&transaction.request) {
                Some(leg) => leg.receive(transaction).await,
                None => no_such_call(&transaction).await,
            },
            Method::Invite => {
                let leg = CallLeg::received(Arc::clone(self), Arc::clone(&transaction));
                self.legs.insert(leg.id().clone(), leg.clone());
                if !offer(incoming, Incoming::Call(leg.clone())) {
                    leg.dismiss(StatusCode::SERVICE_UNAVAILABLE, None).await;
                }
            }
            Method::Register => {
                if !offer(incoming, Incoming::Register(Arc::clone(&transaction))) {
                    let overloaded = StatusCode::SERVICE_UNAVAILABLE;
                    transaction
                        .dismiss(transaction.request.response(overloaded))
                        .await;
                }
            }
            Method::Bye | Method::Notify | Method::Info | Method::Update | Method::Refer => {
                no_such_call(&transaction).await;
            }
            Method::Ack | Method::Other(_) => {
                let refusal = transaction
                    .request
                    .response(StatusCode::METHOD_NOT_ALLOWED)
                    .with_header(headers::ALLOW, Method::ALLOWED);
                transaction.dismiss(refusal).await;
            }
        }
    }

    /// Leg named by the tag we chose, if the rest of the message agrees.
    fn leg_of(&self, request: &Request) -> Option<CallLeg> {
        let tag = request.to().ok()?.tag()?.to_string();
        self.legs
            .get(&LegId(tag))
            .filter(|leg| leg.owns(request))
            .map(|leg| leg.clone())
    }

    async fn cancel(&self, cancel: &Arc<ServerTransaction>) {
        let Some(invite) = self.transactions.cancelled_invite(&cancel.request) else {
            return no_such_call(cancel).await;
        };
        cancel.reply(StatusCode::OK).await;
        let leg = self
            .legs
            .iter()
            .find(|leg| leg.waits_on(&invite))
            .map(|leg| leg.clone());
        if let Some(leg) = leg {
            leg.receive_cancel().await;
        }
    }

    fn capabilities(&self, transaction: &ServerTransaction) -> Response {
        transaction
            .request
            .response(StatusCode::OK)
            .with_to_tag(&crate::token::random_token(8))
            .with_header(headers::ALLOW, Method::ALLOWED)
            .with_header(headers::ACCEPT, "application/sdp")
            .with_header(headers::USER_AGENT, &self.user_agent)
    }
}

async fn no_such_call(transaction: &Arc<ServerTransaction>) {
    let refusal = transaction.request.response(StatusCode::NO_SUCH_CALL);
    transaction.dismiss(refusal).await;
}

/// Refuse the requests that rely on an extension, as they ask to be
/// (RFC 3261 §8.2.2.3). None is supported.
fn unsupported(request: &Request) -> Option<Response> {
    if request.method == Method::Cancel {
        return None;
    }
    let required: Vec<&str> = request.headers.list(headers::REQUIRE).collect();
    (!required.is_empty()).then(|| {
        request
            .response(StatusCode::BAD_EXTENSION)
            .with_header(headers::UNSUPPORTED, required.join(", "))
    })
}

fn offer(incoming: &mpsc::Sender<Incoming>, request: Incoming) -> bool {
    let accepted = incoming.try_send(request).is_ok();
    if !accepted {
        warn!("the application is overloaded, a request was refused");
    }
    accepted
}
