//! Call transfer (RFC 3515): one party asks the other to call someone else,
//! and is told how it goes.

use std::sync::Arc;

use super::events::LegEvent;
use super::{CallLeg, LegError};
use crate::message::{headers, Method, NameAddr, SipUri, StatusCode};
use crate::transaction::ServerTransaction;

const SIP_FRAGMENT: &str = "message/sipfrag";

impl CallLeg {
    /// Ask the other party to call `target` in our place.
    pub async fn request_transfer(&self, target: &SipUri) -> Result<(), LegError> {
        self.exchange(Method::Refer, |mut refer| {
            let target = NameAddr::new(target.clone());
            refer.headers.push(headers::REFER_TO, target);
            refer.headers.push(headers::CONTACT, self.contact());
            refer
        })
        .await
    }

    /// Tell the party that asked for a transfer how it goes.
    pub async fn report_transfer(&self, status: StatusCode) -> Result<(), LegError> {
        let state = if status.is_provisional() {
            "active;expires=60"
        } else {
            "terminated;reason=noresource"
        };
        let fragment = format!("SIP/2.0 {status} {}\r\n", status.reason());
        self.exchange(Method::Notify, |mut notify| {
            notify.headers.push(headers::EVENT, "refer");
            notify.headers.push(headers::SUBSCRIPTION_STATE, state);
            notify.headers.push(headers::CONTACT, self.contact());
            notify.with_body(SIP_FRAGMENT, fragment)
        })
        .await
    }

    pub(super) async fn receive_refer(&self, transaction: Arc<ServerTransaction>) {
        let target = transaction
            .request
            .headers
            .get(headers::REFER_TO)
            .and_then(|target| NameAddr::parse(target).ok());
        let Some(target) = target else {
            return transaction.reply(StatusCode::BAD_REQUEST).await;
        };
        let accepted = transaction
            .request
            .response(StatusCode::ACCEPTED)
            .with_header(headers::CONTACT, self.contact());
        transaction.respond(accepted).await;
        self.notify(LegEvent::TransferRequested { target: target.uri });
    }

    pub(super) async fn receive_notify(&self, transaction: Arc<ServerTransaction>) {
        let request = &transaction.request;
        if let Some(status) = fragment_status(&request.body) {
            let finished = request
                .headers
                .get(headers::SUBSCRIPTION_STATE)
                .is_some_and(|state| state.starts_with("terminated"));
            self.notify(LegEvent::TransferProgress { status, finished });
        }
        transaction.reply(StatusCode::OK).await;
    }
}

/// Status of the first line of a `message/sipfrag` body.
fn fragment_status(body: &[u8]) -> Option<StatusCode> {
    let text = std::str::from_utf8(body).ok()?;
    let status = text.strip_prefix("SIP/2.0 ")?.split(' ').next()?;
    status.trim().parse().ok().map(StatusCode)
}
