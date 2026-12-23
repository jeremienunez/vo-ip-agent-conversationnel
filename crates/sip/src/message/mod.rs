//! SIP messages: how they are read, held in memory and written.
//!
//! | File                  | Role                                     |
//! |-----------------------|------------------------------------------|
//! | `parser`              | Read a message received from the network |
//! | `request`, `response` | The two kinds of messages                |
//! | `headers`             | Headers, in the order they were received |
//! | `method`, `status`    | What is asked, what is answered          |
//! | `uri`, `name_addr`    | Addresses, with or without a name        |
//! | `via`, `cseq`         | The path of a request, and its number    |
//! | `params`              | Parameters of a header or of an address  |
//! | `error`               | Why a message could not be read          |

mod cseq;
mod error;
pub mod headers;
mod method;
mod name_addr;
mod params;
mod parser;
mod request;
mod response;
mod status;
mod uri;
mod via;

pub use cseq::CSeq;
pub use error::ParseError;
pub use headers::Headers;
pub use method::Method;
pub use name_addr::NameAddr;
pub use params::Params;
pub use request::Request;
pub use response::Response;
pub use status::StatusCode;
pub use uri::{percent_decode, SipUri};
pub use via::Via;

/// Anything that travels between two SIP elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Request(Request),
    Response(Response),
}

impl Message {
    /// Read one complete message.
    pub fn parse(data: &[u8]) -> Result<Self, ParseError> {
        parser::parse(data)
    }

    /// Form sent on the network.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Request(request) => request.to_bytes(),
            Self::Response(response) => response.to_bytes(),
        }
    }
}
