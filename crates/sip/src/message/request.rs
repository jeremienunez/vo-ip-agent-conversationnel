use super::headers::{self, Headers};
use super::{CSeq, Method, NameAddr, ParseError, Response, SipUri, StatusCode, Via};

/// A request, such as INVITE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub uri: SipUri,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: Method, uri: SipUri) -> Self {
        Self {
            method,
            uri,
            headers: Headers::default(),
            body: Vec::new(),
        }
    }

    /// Attach a body and describe it.
    #[must_use]
    pub fn with_body(mut self, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        self.headers.set(headers::CONTENT_TYPE, content_type);
        self.body = body.into();
        self
    }

    /// Hop that sent the request to us.
    pub fn via(&self) -> Result<Via, ParseError> {
        let via = self.headers.list(headers::VIA).next();
        Via::parse(via.ok_or(ParseError::new("Via is missing"))?)
    }

    pub fn from(&self) -> Result<NameAddr, ParseError> {
        let from = self.headers.get(headers::FROM);
        NameAddr::parse(from.ok_or(ParseError::new("From is missing"))?)
    }

    pub fn to(&self) -> Result<NameAddr, ParseError> {
        let to = self.headers.get(headers::TO);
        NameAddr::parse(to.ok_or(ParseError::new("To is missing"))?)
    }

    /// Address at which the sender wants the next requests of the dialog.
    pub fn contact(&self) -> Option<NameAddr> {
        let contact = self.headers.list(headers::CONTACT).next()?;
        NameAddr::parse(contact).ok()
    }

    pub fn cseq(&self) -> Result<CSeq, ParseError> {
        let cseq = self.headers.get(headers::CSEQ);
        CSeq::parse(cseq.ok_or(ParseError::new("CSeq is missing"))?)
    }

    pub fn call_id(&self) -> &str {
        self.headers.get(headers::CALL_ID).unwrap_or_default()
    }

    /// Session description carried by the request.
    pub fn sdp(&self) -> Option<String> {
        sdp(&self.headers, &self.body)
    }

    /// Prepare an answer (RFC 3261 §8.2.6).
    pub fn response(&self, status: StatusCode) -> Response {
        let mut response = Response::new(status);
        for name in [
            headers::VIA,
            headers::FROM,
            headers::TO,
            headers::CALL_ID,
            headers::CSEQ,
            headers::TIMESTAMP,
        ] {
            for value in self.headers.lines(name) {
                response.headers.push(name, value);
            }
        }
        response
    }

    /// Check what every request must have (RFC 3261 §8.1.1).
    pub(super) fn validate(&self) -> Result<(), ParseError> {
        self.via()?;
        self.from()?;
        self.to()?;
        if self.call_id().is_empty() {
            return Err(ParseError::new("Call-ID is missing"));
        }
        if self.cseq()?.method != self.method {
            return Err(ParseError::new("CSeq names another method"));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let start = format!("{} {} SIP/2.0", self.method, self.uri);
        serialize(&start, &self.headers, &self.body)
    }
}

pub(super) fn sdp(headers: &Headers, body: &[u8]) -> Option<String> {
    let is_sdp = headers
        .get(headers::CONTENT_TYPE)?
        .split(';')
        .next()?
        .trim()
        .eq_ignore_ascii_case("application/sdp");
    (is_sdp && !body.is_empty()).then(|| String::from_utf8_lossy(body).into_owned())
}

pub(super) fn serialize(start_line: &str, headers: &Headers, body: &[u8]) -> Vec<u8> {
    // The length is computed here, whatever the headers say.
    let mut headers = headers.clone();
    headers.remove(headers::CONTENT_LENGTH);
    let length = body.len();
    let mut bytes =
        format!("{start_line}\r\n{headers}Content-Length: {length}\r\n\r\n").into_bytes();
    bytes.extend_from_slice(body);
    bytes
}
