//! Signalling service: the telephone exchange itself. Phones register here,
//! and their calls go through here.
//!
//! ```text
//!              adapters                 voip-core                adapters
//!
//!  phones ──▶ sip ───────────▶ phone book, calls, transfers ──▶ media ◀── phones
//!  REST API ─▶ grpc ─────────▶            │                 ──▶ accounts
//!                                         ▼
//!                                     observers ──▶ metrics, NATS, PostgreSQL
//! ```
//!
//! | Module         | Role                                                    |
//! |----------------|---------------------------------------------------------|
//! | `config`       | Settings, from environment variables                    |
//! | `adapters`     | Plug the rules of `voip-core` into the real world       |
//! | `service`      | Assemble everything, start and stop in order            |
//! | `open_files`   | Room for the sockets of many calls                      |
//! | `housekeeping` | What must be done every few seconds                     |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod adapters;
pub mod config;
mod housekeeping;
#[cfg(unix)]
pub mod open_files;
mod service;

pub use service::SignallingService;
