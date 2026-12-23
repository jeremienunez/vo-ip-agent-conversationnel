//! Rules of the telephone service. This crate opens no socket and knows no
//! database: it says what it needs in `ports`, and the services plug the real
//! thing in.
//!
//! | Folder     | Role                                                        |
//! |------------|-------------------------------------------------------------|
//! | `domain`   | The words of the trade: address, phone, call, quality       |
//! | `ports`    | What the rules need from the outside, as traits             |
//! | `usecases` | What the service does: register, call, transfer, protect    |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod domain;
mod error;
pub mod ports;
pub mod usecases;

pub use error::CoreError;
