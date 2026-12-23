//! Digest authentication (RFC 2617 and RFC 3261 §22): the password never
//! travels, only a proof that depends on a challenge of the server.
//!
//! | File          | Role                                            |
//! |---------------|-------------------------------------------------|
//! | `credentials` | What travels: the proof, and how it is computed |
//! | `client`      | Answer a challenge                              |
//! | `server`      | Challenge, and check the answers                |

mod client;
mod credentials;
mod server;

pub use client::answer_challenge;
pub use credentials::{Credentials, Login};
pub use server::{DigestServer, Verdict};
