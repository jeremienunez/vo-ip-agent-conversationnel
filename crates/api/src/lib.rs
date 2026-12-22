//! REST API of the platform.
//!
//! The API owns no call: it drives the signalling service over gRPC, and reads
//! users, devices and the call journal from PostgreSQL.

pub mod auth;
pub mod config;
pub mod error;
mod models;
mod routes;

use std::time::Duration;

use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Endpoint};
use tracing::info;

use voip_common::proto::sip::sip_service_client::SipServiceClient;
use voip_common::service_token::SendToken;
use voip_common::{Metrics, Result, Storage, VoipError};

use crate::auth::JwtKeys;
use crate::config::ApiConfig;

pub use routes::router;

const SIGNALLING_TIMEOUT: Duration = Duration::from_secs(5);

/// State shared by the handlers.
#[derive(Clone)]
pub struct AppState {
    pub(crate) jwt: JwtKeys,
    pub(crate) signalling: SipServiceClient<InterceptedService<Channel, SendToken>>,
    pub(crate) storage: Option<Storage>,
    pub(crate) sip_domain: String,
    pub(crate) metrics: Metrics,
    pub(crate) requests: prometheus::CounterVec,
    pub(crate) latency: prometheus::HistogramVec,
}

impl AppState {
    /// Prepare the state. The connection to the signalling service is opened
    /// on first use and re-opened as needed, so both can start in any order.
    pub fn new(config: &ApiConfig, storage: Option<Storage>, metrics: &Metrics) -> Result<Self> {
        let channel = Endpoint::from_shared(config.signalling_url.clone())
            .map_err(|e| VoipError::Config(format!("SIGNALLING_GRPC_URL is invalid: {e}")))?
            .connect_timeout(SIGNALLING_TIMEOUT)
            .timeout(SIGNALLING_TIMEOUT)
            .connect_lazy();
        Ok(Self {
            jwt: config.jwt.clone(),
            signalling: SipServiceClient::with_interceptor(
                channel,
                SendToken(config.signalling_token.clone()),
            ),
            storage,
            sip_domain: config.sip_domain.clone(),
            metrics: metrics.clone(),
            requests: metrics.register_counter_vec(
                "voip_api_requests_total",
                "HTTP requests",
                &["method", "route", "status"],
            ),
            latency: metrics.register_histogram_vec(
                "voip_api_request_duration_seconds",
                "HTTP request duration",
                &["method", "route"],
            ),
        })
    }
}

/// Serve the API until `stop` resolves.
pub async fn serve(
    listener: tokio::net::TcpListener,
    state: AppState,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    info!(addr = %listener.local_addr()?, "REST API ready");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(stop)
        .await?;
    Ok(())
}
