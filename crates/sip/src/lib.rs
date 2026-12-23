//! SIP stack of the platform (RFC 3261), written for it and without any
//! telephony library.
//!
//! Each folder is one layer of the protocol, and only knows the ones above it
//! in this list:
//!
//! | Folder        | Role                                                    |
//! |---------------|---------------------------------------------------------|
//! | `message`     | Read and write requests, responses and their headers    |
//! | `auth`        | Digest authentication, on both sides                    |
//! | `transport`   | Move messages over UDP, TCP and TLS                     |
//! | `transaction` | Retransmissions, timeouts, one answer per request       |
//! | `dialog`      | What two phones remember of each other during a call    |
//! | `endpoint`    | What an application uses: incoming requests, call legs  |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod auth;
pub mod dialog;
pub mod endpoint;
pub mod message;
mod token;
pub mod transaction;
pub mod transport;

pub use endpoint::{CallLeg, Endpoint, EndpointConfig, Incoming, LegEvent, LegEvents, LegId};
pub use message::{Headers, Message, Method, NameAddr, Request, Response, SipUri, StatusCode};
pub use transport::{Peer, Protocol};
