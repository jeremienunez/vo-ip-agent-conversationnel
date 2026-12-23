//! Phones, over SIP.
//!
//! | File        | Role                                                       |
//! |-------------|------------------------------------------------------------|
//! | `server`    | Receive the requests of the phones                         |
//! | `identity`  | Who sent this request?                                     |
//! | `registrar` | REGISTER: a phone tells where it can be called             |
//! | `calls`     | INVITE: a phone calls                                      |
//! | `lines`     | Talk to the phones during a call                           |
//! | `address`   | SIP addresses, and what they mean here                     |

mod address;
mod calls;
mod identity;
mod lines;
mod registrar;
mod server;

pub use identity::IdentityCheck;
pub use lines::SipLines;
pub use registrar::Registrar;
pub use server::SipServer;
