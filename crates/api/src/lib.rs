//! REST API of the platform.
//!
//! The API owns no call: it drives the signalling service over gRPC, and reads
//! users, devices and the call journal from PostgreSQL.
//!
//! | Module            | Role                                                 |
//! |-------------------|------------------------------------------------------|
//! | `config`          | Settings, from environment variables                 |
//! | `auth`            | Access tokens, and what their bearers may do         |
//! | `routes`          | One file per kind of resource                        |
//! | `views`           | JSON documents sent to the clients                   |
//! | `error`           | Errors, as the clients see them                      |
//! | `signalling`      | Client of the signalling service                     |
//! | `request_metrics` | Requests counted and timed for Prometheus            |

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod auth;
pub mod config;
mod error;
mod request_metrics;
mod routes;
mod signalling;
mod views;

use std::future::Future;

use tokio::net::TcpListener;
use tracing::info;

use voip_common::{Metrics, Result, Storage};

use crate::auth::JwtKeys;
use crate::config::ApiConfig;
use crate::request_metrics::RequestMetrics;
use crate::signalling::Signalling;

pub use routes::router;

/// State shared by the handlers.
#[derive(Clone)]
pub struct AppState {
    jwt: JwtKeys,
    signalling: Signalling,
    storage: Option<Storage>,
    sip_domain: String,
    metrics: Metrics,
    requests: RequestMetrics,
}

impl AppState {
    /// Prepare the state. The signalling service is contacted on first use, so
    /// both can start in any order.
    pub fn new(config: &ApiConfig, storage: Option<Storage>, metrics: &Metrics) -> Result<Self> {
        Ok(Self {
            jwt: config.jwt.clone(),
            signalling: Signalling::new(&config.signalling_url, config.signalling_token.clone())?,
            storage,
            sip_domain: config.sip_domain.clone(),
            metrics: metrics.clone(),
            requests: RequestMetrics::new(metrics)?,
        })
    }
}

/// Serve the API until `stop` resolves.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    info!(addr = %listener.local_addr()?, "REST API ready");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(stop)
        .await?;
    Ok(())
}
