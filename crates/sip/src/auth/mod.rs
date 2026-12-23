//! Digest authentication (RFC 2617 and RFC 3261 §22): the password never
//! travels, only a proof that depends on a challenge of the server.

mod client;
mod credentials;
mod server;

pub use client::answer_challenge;
pub use credentials::{Credentials, Login};
pub use server::{DigestServer, Verdict};
