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
//! | `housekeeping` | What must be done every few seconds                     |

pub mod adapters;
pub mod config;
mod housekeeping;
mod service;

pub use service::SignallingService;
