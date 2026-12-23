use thiserror::Error;

use super::Response;

/// Why a message could not be read.
#[derive(Debug, Error)]
#[error("{reason}")]
pub struct ParseError {
    pub reason: &'static str,
    /// Answer to give, when the message was a request clear enough to be
    /// answered.
    pub reply: Option<Box<Response>>,
}

impl ParseError {
    pub(crate) const fn new(reason: &'static str) -> Self {
        Self {
            reason,
            reply: None,
        }
    }
}
