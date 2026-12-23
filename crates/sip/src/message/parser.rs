//! Reads the messages received from the network. Nothing in them can be
//! trusted: every length is checked and every error is an ordinary result.

use super::headers::{self, full_name, Headers};
use super::method::is_token;
use super::{Message, Method, ParseError, Request, Response, SipUri, StatusCode};

/// More headers than any real phone sends.
const MAX_HEADERS: usize = 128;
/// Proxies that a message may go through: the usual `Max-Forwards`. Each request
/// of the dialog repeats their list.
const MAX_HOPS: usize = 70;

pub(super) fn parse(data: &[u8]) -> Result<Message, ParseError> {
    let (head, body) = split_head(data).ok_or(ParseError::new("the headers do not end"))?;
    let head =
        std::str::from_utf8(head).map_err(|_| ParseError::new("the headers are not UTF-8"))?;
    let (start_line, rest) = head.split_once('\n').unwrap_or((head, ""));
    let start_line = start_line.trim_end_matches('\r');
    let headers = parse_headers(rest)?;
    let body = delimit_body(&headers, body)?;

    match start_line.strip_prefix("SIP/2.0 ") {
        Some(status_line) => parse_response(status_line, headers, body),
        None => parse_request(start_line, headers, body),
    }
}

/// Separate the start line and the headers from the body. The empty lines sent
/// before a message are skipped (RFC 3261 §7.5).
pub(crate) fn split_head(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let start = data.iter().position(|b| !matches!(b, b'\r' | b'\n'))?;
    let data = &data[start..];
    let end = data.windows(4).position(|window| window == b"\r\n\r\n")?;
    Some((&data[..end], &data[end + 4..]))
}

fn parse_headers(text: &str) -> Result<Headers, ParseError> {
    let mut headers = Headers::default();
    for line in unfold(text) {
        let (name, value) = line
            .split_once(':')
            .ok_or(ParseError::new("a header has no colon"))?;
        let name = name.trim_end();
        if !is_token(name) {
            return Err(ParseError::new("the name of a header is not valid"));
        }
        if headers.len() == MAX_HEADERS {
            return Err(ParseError::new("too many headers"));
        }
        headers.push(full_name(name).to_string(), value.trim());
    }
    if [headers::VIA, headers::RECORD_ROUTE]
        .into_iter()
        .any(|name| headers.list(name).count() > MAX_HOPS)
    {
        return Err(ParseError::new("too many hops"));
    }
    Ok(headers)
}

/// Lines of the headers, joined when a value continues on the next one.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n').map(|line| line.trim_end_matches('\r')) {
        match lines.last_mut() {
            Some(previous) if line.starts_with([' ', '\t']) => {
                previous.push(' ');
                previous.push_str(line.trim_start());
            }
            _ if line.is_empty() => {}
            _ => lines.push(line.to_string()),
        }
    }
    lines
}

/// `Content-Length` bytes, or everything when the header is absent, which only
/// happens on UDP.
fn delimit_body<'a>(headers: &Headers, body: &'a [u8]) -> Result<&'a [u8], ParseError> {
    let Some(length) = headers.get(headers::CONTENT_LENGTH) else {
        return Ok(body);
    };
    let length: usize = length
        .parse()
        .map_err(|_| ParseError::new("Content-Length is not a number"))?;
    body.get(..length)
        .ok_or(ParseError::new("the body is truncated"))
}

fn parse_request(line: &str, headers: Headers, body: &[u8]) -> Result<Message, ParseError> {
    let mut parts = line.split(' ');
    let (Some(method), Some(uri), Some("SIP/2.0"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ParseError::new("the first line is not SIP"));
    };
    let method = Method::parse(method)?;
    // Placeholder, only used to answer a request whose address is not valid.
    let mut request = Request::new(method, SipUri::new(None, "invalid", None));
    request.headers = headers;
    request.body = body.to_vec();
    let checked = SipUri::parse(uri).and_then(|uri| {
        request.uri = uri;
        request.validate()
    });
    match checked {
        Ok(()) => Ok(Message::Request(request)),
        Err(error) => Err(ParseError {
            reason: error.reason,
            reply: bad_request(&request, error.reason),
        }),
    }
}

/// ACK is never answered, and an answer needs a path to follow.
fn bad_request(request: &Request, reason: &str) -> Option<Box<Response>> {
    if request.method == Method::Ack || request.via().is_err() {
        return None;
    }
    let mut response = request.response(StatusCode::BAD_REQUEST);
    response.reason = format!("Bad Request ({reason})");
    Some(Box::new(response))
}

fn parse_response(line: &str, headers: Headers, body: &[u8]) -> Result<Message, ParseError> {
    let (status, reason) = line.split_once(' ').unwrap_or((line, ""));
    let status = status
        .parse()
        .ok()
        .filter(|status| (100..700).contains(status))
        .ok_or(ParseError::new("the status is not valid"))?;
    let response = Response {
        status: StatusCode(status),
        reason: reason.to_string(),
        headers,
        body: body.to_vec(),
    };
    response.via()?;
    response.cseq()?;
    Ok(Message::Response(response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const INVITE: &str = "INVITE sip:bob@pbx.test SIP/2.0\r\n\
        v: SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bK1;rport\r\n\
        Max-Forwards: 70\r\n\
        f: \"Alice\" <sip:alice@pbx.test>;tag=a\r\n\
        To: <sip:bob@pbx.test>\r\n\
        Call-ID: 1@192.0.2.1\r\n\
        CSeq: 1 INVITE\r\n\
        Subject: a\r\n\t folded value\r\n\
        c: application/sdp\r\n\
        l: 5\r\n\r\nv=0\r\nignored";

    fn request(text: &str) -> Request {
        match Message::parse(text.as_bytes()) {
            Ok(Message::Request(request)) => request,
            other => panic!("not a request: {other:?}"),
        }
    }

    fn refused(text: &str) -> ParseError {
        Message::parse(text.as_bytes()).expect_err(text)
    }

    #[test]
    fn compact_and_folded_headers_are_read() {
        let invite = request(INVITE);
        assert_eq!(invite.method, Method::Invite);
        assert_eq!(invite.via().unwrap().branch(), Some("z9hG4bK1"));
        assert_eq!(invite.from().unwrap().tag(), Some("a"));
        assert_eq!(invite.headers.get("Subject"), Some("a folded value"));
        assert_eq!(invite.sdp().as_deref(), Some("v=0\r\n"));
    }

    #[test]
    fn a_message_is_written_as_it_was_read() {
        let invite = request(INVITE);
        let again = request(std::str::from_utf8(&invite.to_bytes()).unwrap());
        assert_eq!(again.uri, invite.uri);
        assert_eq!(again.body, invite.body);
        assert_eq!(again.to().unwrap(), invite.to().unwrap());
    }

    #[test]
    fn responses_copy_what_identifies_the_request() {
        let response = request(INVITE)
            .response(StatusCode::BUSY_HERE)
            .with_to_tag("b");
        let Message::Response(read) = Message::parse(&response.to_bytes()).unwrap() else {
            panic!("not a response");
        };
        assert_eq!(read.status.0, 486);
        assert_eq!(read.reason, "Busy Here");
        assert_eq!(read.to().unwrap().tag(), Some("b"));
        assert_eq!(read.cseq().unwrap().number, 1);
        // The tag already chosen is kept.
        assert_eq!(read.with_to_tag("c").to().unwrap().tag(), Some("b"));
    }

    #[test]
    fn broken_requests_are_answered_when_possible() {
        let wrong_uri = INVITE.replace("sip:bob@pbx.test SIP", "tel:123 SIP");
        assert_eq!(refused(&wrong_uri).reply.unwrap().status.0, 400);
        let wrong_cseq = INVITE.replace("1 INVITE", "1 BYE");
        assert_eq!(refused(&wrong_cseq).reply.unwrap().status.0, 400);
        let no_via = INVITE.replace("v: SIP", "X: SIP");
        assert!(refused(&no_via).reply.is_none());
        let ack = INVITE
            .replace("INVITE", "ACK")
            .replace("tel", "x")
            .replace("1 ACK", "x");
        assert!(refused(&ack).reply.is_none());
    }

    #[test]
    fn nonsense_is_refused() {
        for text in [
            "",
            "\r\n\r\n",
            "GET / HTTP/1.1\r\n\r\n",
            "SIP/2.0 99 Low\r\n\r\n",
            "SIP/2.0 200 OK\r\n\r\n",
            "INVITE sip:a@h SIP/2.0\r\nno colon\r\n\r\n",
            "INVITE sip:a@h SIP/2.0\r\nbad name: x\r\n\r\n",
        ] {
            refused(text);
        }
        refused(&INVITE.replace("l: 5", "l: 500"));
        refused(&INVITE.replace("l: 5", "l: -1"));
        let many = "X: 1\r\n".repeat(MAX_HEADERS + 1);
        refused(&INVITE.replace("Max-Forwards: 70\r\n", &many));
        let long = format!("Record-Route: {}\r\n", "<sip:h>,".repeat(MAX_HOPS + 1));
        refused(&INVITE.replace("Max-Forwards: 70\r\n", &long));
    }

    proptest! {
        #[test]
        fn no_input_can_break_the_parser(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = Message::parse(&data);
        }

        #[test]
        fn a_damaged_message_cannot_break_the_parser(
            position in 0..INVITE.len(),
            replacement in proptest::collection::vec(any::<u8>(), 0..8),
        ) {
            let mut data = INVITE.as_bytes().to_vec();
            let end = (position + replacement.len()).min(data.len());
            data.splice(position..end, replacement);
            if let Ok(message) = Message::parse(&data) {
                // What was accepted can be written and read again.
                prop_assert!(Message::parse(&message.to_bytes()).is_ok());
            }
        }
    }
}
