use super::headers::{self, Headers};
use super::request::{sdp, serialize};
use super::{CSeq, NameAddr, ParseError, StatusCode, Via};

/// Answer to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: StatusCode,
    pub reason: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: StatusCode) -> Self {
        Self {
            status,
            reason: status.reason().to_string(),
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

    #[must_use]
    pub fn with_header(mut self, name: &'static str, value: impl std::fmt::Display) -> Self {
        self.headers.push(name, value);
        self
    }

    /// Name this side of the dialog, unless the request already did.
    #[must_use]
    pub fn with_to_tag(mut self, tag: &str) -> Self {
        if let Ok(to) = self.to() {
            if to.tag().is_none() {
                self.headers.set(headers::TO, to.with_tag(tag));
            }
        }
        self
    }

    pub fn via(&self) -> Result<Via, ParseError> {
        let via = self.headers.list(headers::VIA).next();
        Via::parse(via.ok_or(ParseError::new("Via is missing"))?)
    }

    pub fn to(&self) -> Result<NameAddr, ParseError> {
        let to = self.headers.get(headers::TO);
        NameAddr::parse(to.ok_or(ParseError::new("To is missing"))?)
    }

    pub fn cseq(&self) -> Result<CSeq, ParseError> {
        let cseq = self.headers.get(headers::CSEQ);
        CSeq::parse(cseq.ok_or(ParseError::new("CSeq is missing"))?)
    }

    pub fn contact(&self) -> Option<NameAddr> {
        let contact = self.headers.list(headers::CONTACT).next()?;
        NameAddr::parse(contact).ok()
    }

    /// Session description carried by the response.
    pub fn sdp(&self) -> Option<String> {
        sdp(&self.headers, &self.body)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        // The phrase of a remote party may contain anything.
        let reason = self.reason.replace(['\r', '\n'], " ");
        let start = format!("SIP/2.0 {} {reason}", self.status);
        serialize(&start, &self.headers, &self.body)
    }
}
