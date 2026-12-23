//! Calls that we place.

use std::sync::Arc;

use tracing::debug;

use super::events::{LegEvent, LegEvents};
use super::leg::status_of;
use super::{authorize, CallLeg, Core};
use crate::auth::Login;
use crate::dialog::Dialog;
use crate::message::{Method, NameAddr, Request, Response, SipUri, StatusCode};
use crate::transaction::{ClientEvent, ClientTransaction};
use crate::transport::Peer;

/// Whom to call, and how to introduce ourselves.
pub struct OutgoingCall {
    pub uri: SipUri,
    /// Where to send the messages.
    pub peer: Peer,
    pub from: NameAddr,
    pub to: NameAddr,
    pub sdp: String,
    /// Used if the other party asks who we are.
    pub login: Option<Login>,
}

pub(super) fn start(core: &Arc<Core>, call: OutgoingCall, events: LegEvents) -> CallLeg {
    let leg = CallLeg::calling(Arc::clone(core), call.peer, events);
    core.legs.insert(leg.id().clone(), leg.clone());

    let mut invite = Request::new(Method::Invite, call.uri);
    let from = call.from.with_tag(&leg.id().0);
    core.identify(&mut invite, &from, &call.to, call.peer);
    let invite = invite.with_body("application/sdp", call.sdp);
    tokio::spawn(follow(Arc::clone(core), leg.clone(), invite, call.login));
    leg
}

/// Send the INVITE and follow it until the call is answered or fails.
async fn follow(core: Arc<Core>, leg: CallLeg, invite: Request, login: Option<Login>) {
    let mut transaction = core.transactions.request(invite.clone(), leg.peer());
    let mut login = login;
    loop {
        let response = match transaction.next().await {
            ClientEvent::Response(response) => response,
            ClientEvent::Failed(error) => return leg.fail(status_of(error), &error.to_string()),
        };
        match response.status {
            status if status.is_provisional() => {
                leg.note_progress(transaction.handle());
                if (180..200).contains(&status.0) {
                    leg.notify(LegEvent::Ringing);
                }
            }
            status if status.is_success() => {
                return establish(&core, &leg, &transaction, &response).await;
            }
            StatusCode(status) => {
                let retry = login
                    .take()
                    .filter(|_| !leg.is_cancelled())
                    .and_then(|login| authorize(&invite, &response, &login));
                let Some(authorized) = retry else {
                    return leg.fail(StatusCode(status), &response.reason);
                };
                leg.start_again();
                transaction = core.transactions.request(authorized, leg.peer());
            }
        }
    }
}

async fn establish(
    core: &Core,
    leg: &CallLeg,
    transaction: &ClientTransaction,
    acceptance: &Response,
) {
    let invite = &transaction.request;
    let number = invite.cseq().map_or(1, |cseq| cseq.number);
    let Some(dialog) = Dialog::from_sent(invite, acceptance) else {
        return leg.fail(StatusCode::SERVER_ERROR, "the answer is not usable");
    };
    let mut ack = dialog.ack(number);
    core.transactions.prepare_ack(&mut ack, leg.peer().protocol);
    // Before the ACK: once they receive it, they can hang up at any time.
    let wanted = leg.establish(dialog, acceptance.sdp(), || transaction.acknowledge(&ack));
    if !wanted.await {
        // The answer crossed our cancellation.
        debug!(leg = %leg.id(), "answered too late, hanging up");
        leg.hang_up().await;
    }
}
