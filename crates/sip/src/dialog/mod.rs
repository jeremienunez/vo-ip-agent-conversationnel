//! Dialogs (RFC 3261 §12): what both sides remember of each other between the
//! answer and the hang-up.

use crate::message::{headers, CSeq, Method, NameAddr, Request, Response, SipUri};

/// Shared state of an established call.
#[derive(Debug, Clone)]
pub struct Dialog {
    call_id: String,
    /// This side, with its tag.
    local: NameAddr,
    /// The other side, with its tag.
    remote: NameAddr,
    /// Address the other side wants to be reached at.
    remote_target: SipUri,
    /// Proxies the requests must go through.
    route_set: Vec<String>,
    local_cseq: u32,
    remote_cseq: u32,
}

impl Dialog {
    /// Dialog created by accepting `invite`. `None` if the request does not
    /// say how to reach its sender.
    pub fn from_received(invite: &Request, local_tag: &str) -> Option<Self> {
        Some(Self {
            call_id: invite.call_id().to_string(),
            local: invite.to().ok()?.with_tag(local_tag),
            remote: invite.from().ok()?,
            remote_target: invite.contact()?.uri,
            route_set: owned(invite.headers.list(headers::RECORD_ROUTE)),
            local_cseq: 0,
            remote_cseq: invite.cseq().ok()?.number,
        })
    }

    /// Dialog created by the acceptance of our `invite`.
    pub fn from_sent(invite: &Request, acceptance: &Response) -> Option<Self> {
        let mut route_set = owned(acceptance.headers.list(headers::RECORD_ROUTE));
        route_set.reverse();
        Some(Self {
            call_id: invite.call_id().to_string(),
            local: invite.from().ok()?,
            remote: acceptance.to().ok()?,
            remote_target: acceptance
                .contact()
                .map_or_else(|| invite.uri.clone(), |contact| contact.uri),
            route_set,
            local_cseq: invite.cseq().ok()?.number,
            remote_cseq: 0,
        })
    }

    /// Whether `request` was sent by the other side of this dialog.
    pub fn owns(&self, request: &Request) -> bool {
        request.call_id() == self.call_id
            && request
                .from()
                .is_ok_and(|from| from.tag() == self.remote.tag())
    }

    /// Take note of a request received in the dialog. Returns `false` when it
    /// is older than the previous one.
    pub fn accept(&mut self, request: &Request) -> bool {
        let Ok(cseq) = request.cseq() else {
            return false;
        };
        if cseq.number < self.remote_cseq {
            return false;
        }
        self.remote_cseq = cseq.number;
        if matches!(request.method, Method::Invite | Method::Update) {
            if let Some(contact) = request.contact() {
                // The phone may have changed network.
                self.remote_target = contact.uri;
            }
        }
        true
    }

    /// Take note of the address given when the other side accepts a change.
    pub fn set_remote_target(&mut self, acceptance: &Response) {
        if let Some(contact) = acceptance.contact() {
            self.remote_target = contact.uri;
        }
    }

    /// Prepare the next request to the other side.
    pub fn request(&mut self, method: Method) -> Request {
        self.local_cseq += 1;
        self.numbered(method, self.local_cseq)
    }

    /// Prepare the ACK of the INVITE sent with this number.
    pub fn ack(&self, invite: u32) -> Request {
        self.numbered(Method::Ack, invite)
    }

    /// `Call-ID` and tags, as another phone names this dialog in `Replaces`:
    /// (`call-id`, tag of this side, tag of the other side).
    pub fn identifiers(&self) -> (&str, &str, &str) {
        (
            &self.call_id,
            self.local.tag().unwrap_or_default(),
            self.remote.tag().unwrap_or_default(),
        )
    }

    fn numbered(&self, method: Method, number: u32) -> Request {
        let mut request = Request::new(method.clone(), self.remote_target.clone());
        // A Request-URI has no headers.
        request.uri.headers = None;
        let headers = &mut request.headers;
        headers.push(headers::MAX_FORWARDS, 70);
        for route in &self.route_set {
            headers.push(headers::ROUTE, route);
        }
        headers.push(headers::FROM, &self.local);
        headers.push(headers::TO, &self.remote);
        headers.push(headers::CALL_ID, &self.call_id);
        headers.push(headers::CSEQ, CSeq { number, method });
        request
    }
}

fn owned<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    values.map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Message, StatusCode};

    fn invite() -> Request {
        let text = "INVITE sip:bob@pbx.test SIP/2.0\r\n\
            Via: SIP/2.0/UDP 192.0.2.1;branch=z9hG4bK1\r\n\
            Record-Route: <sip:p1.test;lr>, <sip:p2.test;lr>\r\n\
            From: <sip:alice@pbx.test>;tag=a\r\nTo: <sip:bob@pbx.test>\r\n\
            Contact: <sip:alice@192.0.2.1:5070>\r\n\
            Call-ID: c1\r\nCSeq: 7 INVITE\r\n\r\n";
        match Message::parse(text.as_bytes()) {
            Ok(Message::Request(request)) => request,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn both_sides_of_a_call_agree() {
        let invite = invite();
        let mut callee = Dialog::from_received(&invite, "b").unwrap();
        let mut acceptance = invite.response(StatusCode::OK).with_to_tag("b");
        for route in invite.headers.lines(headers::RECORD_ROUTE) {
            acceptance.headers.push(headers::RECORD_ROUTE, route);
        }
        let mut caller = Dialog::from_sent(&invite, &acceptance).unwrap();

        let bye = caller.request(Method::Bye);
        assert_eq!(bye.cseq().unwrap().number, 8);
        assert!(callee.owns(&bye) && callee.accept(&bye));
        assert_eq!(
            bye.headers.list(headers::ROUTE).collect::<Vec<_>>(),
            ["<sip:p2.test;lr>", "<sip:p1.test;lr>"]
        );

        let bye = callee.request(Method::Bye);
        assert_eq!(bye.uri.to_string(), "sip:alice@192.0.2.1:5070");
        assert!(caller.owns(&bye) && caller.accept(&bye));
        assert_eq!(caller.identifiers(), ("c1", "a", "b"));
    }

    #[test]
    fn old_or_foreign_requests_are_not_accepted() {
        let mut dialog = Dialog::from_received(&invite(), "b").unwrap();
        let mut old = invite();
        old.headers.set(headers::CSEQ, "6 INVITE");
        assert!(dialog.owns(&old) && !dialog.accept(&old));
        let mut foreign = invite();
        foreign
            .headers
            .set(headers::FROM, "<sip:alice@pbx.test>;tag=z");
        assert!(!dialog.owns(&foreign));
    }

    #[test]
    fn a_new_contact_moves_the_target() {
        let mut dialog = Dialog::from_received(&invite(), "b").unwrap();
        let mut update = invite();
        update
            .headers
            .set(headers::CONTACT, "<sip:alice@198.51.100.9>");
        assert!(dialog.accept(&update));
        let bye = dialog.request(Method::Bye);
        assert_eq!(bye.uri.to_string(), "sip:alice@198.51.100.9");
    }
}
