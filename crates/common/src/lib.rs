//! What every service of the platform needs.
//!
//! | Module          | Role                                                  |
//! |-----------------|-------------------------------------------------------|
//! | `config`, `env` | Settings, read from environment variables             |
//! | `service`       | Start and stop of a service                           |
//! | `errors`        | Errors, and their gRPC and HTTP translations          |
//! | `storage`       | PostgreSQL: users, devices, call journal              |
//! | `event_bus`     | NATS: events of the platform                          |
//! | `telemetry`     | Logs, traces and metrics                              |
//! | `discovery`     | Registration with Consul                              |
//! | `proto`         | gRPC contracts between the services                   |
//! | `service_token` | Secret the services show each other                   |
//! | `digest`        | Secrets of the SIP accounts                           |
//! | `paging`        | Lists returned page by page                           |
//! | `dates`         | Dates, as they are written for others                 |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod config;
pub mod dates;
pub mod digest;
pub mod discovery;
pub mod env;
pub mod errors;
pub mod event_bus;
pub mod paging;
pub mod proto;
pub mod service;
pub mod service_token;
pub mod storage;
pub mod telemetry;

pub use config::ServiceConfig;
pub use discovery::{ConsulRegistration, ServiceEndpoint};
pub use env::Env;
pub use errors::{Result, VoipError};
pub use event_bus::EventBus;
pub use service::{init_service, shutdown_signal, ServiceContext, ServiceInfo};
pub use service_token::ServiceToken;
pub use storage::Storage;
pub use telemetry::{init_telemetry, Metrics, TelemetryGuard};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
