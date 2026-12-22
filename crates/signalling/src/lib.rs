//! Signalling service: SIP registrar and back-to-back user agent.
//!
//! ```text
//!  phones ──SIP──▶ sip ──▶ engine ──▶ media relay ◀──RTP── phones
//!                   │         │
//!                   ▼         ▼
//!               location    calls ──▶ metrics, NATS, PostgreSQL
//!                   ▲         ▲
//!                   └── grpc ─┘ ◀── REST API
//! ```

pub mod accounts;
pub mod admin;
pub mod attempts;
pub mod calls;
pub mod config;
pub mod engine;
pub mod grpc;
pub mod legs;
pub mod location;
pub mod sip;
pub mod uri;

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rvoip_sip::{CallbackPeer, Config, ShutdownHandle};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{self, MissedTickBehavior};
use tokio_stream::wrappers::TcpListenerStream;
use tracing::{error, info, warn};

use voip_common::proto::common::EventType;
use voip_common::proto::sip::sip_service_server::SipServiceServer;
use voip_common::service_token::RequireToken;
use voip_common::{Result, ServiceContext, VoipError};
use voip_media::MediaRelay;

use crate::accounts::Accounts;
use crate::admin::AdminState;
use crate::attempts::{AttemptLimiter, LimitedAuth};
use crate::calls::{Calls, Notice, Writers};
use crate::config::SipConfig;
use crate::engine::CallEngine;
use crate::grpc::ControlApi;
use crate::legs::LegRouter;
use crate::location::LocationService;
use crate::sip::SipFrontend;

const HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(5);
/// Time given to each step of an orderly stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// A running signalling service.
pub struct SignallingService {
    engine: Arc<CallEngine>,
    relay: Arc<MediaRelay>,
    calls: Arc<Calls>,
    writers: Writers,
    sip_stop: ShutdownHandle,
    stop_tx: watch::Sender<bool>,
    sip_task: JoinHandle<()>,
    /// gRPC, administration, media supervision and housekeeping.
    tasks: Vec<JoinHandle<()>>,
    grpc_addr: SocketAddr,
    admin_addr: SocketAddr,
}

impl SignallingService {
    /// Open the sockets and start serving.
    pub async fn start(config: SipConfig, context: &ServiceContext) -> Result<Self> {
        let metrics = &context.metrics;
        let grpc_listener = bind("GRPC_BIND_ADDR", config.grpc_addr).await?;
        let admin_listener = bind("ADMIN_BIND_ADDR", config.admin_addr).await?;
        let (grpc_addr, admin_addr) = (grpc_listener.local_addr()?, admin_listener.local_addr()?);

        let node = config.advertised_addr.to_string();
        if let Some(storage) = &context.storage {
            let interrupted = storage.close_interrupted_calls(&node).await?;
            if interrupted > 0 {
                warn!(
                    interrupted,
                    "calls were cut by the previous stop of this service"
                );
            }
        }
        if config.accounts.is_empty() && context.storage.is_none() {
            warn!("no account can register: set SIP_ACCOUNTS or DATABASE_URL");
        }

        let (calls, writers) = Calls::new(
            node,
            context.info.name.clone(),
            metrics,
            context.events.clone(),
            context.storage.clone(),
        );
        let location = Arc::new(LocationService::default());
        let accounts = Arc::new(Accounts::new(
            &config.domain,
            &config.accounts,
            context.storage.clone(),
        ));
        let legs = Arc::new(LegRouter::default());
        let attempts = Arc::new(AttemptLimiter::new(
            config.auth_max_failures,
            config.auth_block,
        ));

        let engine_slot = Arc::new(OnceLock::new());
        let frontend = SipFrontend::new(
            config.clone(),
            LimitedAuth::new(&config.domain, Arc::clone(&accounts), Arc::clone(&attempts)),
            Arc::clone(&location),
            Arc::clone(&calls),
            Arc::clone(&legs),
            Arc::clone(&engine_slot),
            metrics,
        );
        let peer = CallbackPeer::new(frontend, stack_config(&config))
            .await
            .map_err(|e| {
                VoipError::Config(format!(
                    "the SIP stack could not start on {}: {e}",
                    config.bind_addr
                ))
            })?;
        let coordinator = Arc::clone(peer.control().coordinator());
        let relay = Arc::new(MediaRelay::new(Arc::clone(&coordinator), metrics));
        let engine = Arc::new(CallEngine::new(
            config.clone(),
            coordinator,
            Arc::clone(&relay),
            accounts,
            Arc::clone(&location),
            Arc::clone(&calls),
            Arc::clone(&legs),
        ));
        let _ = engine_slot.set(Arc::clone(&engine));

        let (stop_tx, stop_rx) = watch::channel(false);
        let control = ControlApi {
            engine: Arc::clone(&engine),
            calls: Arc::clone(&calls),
            location: Arc::clone(&location),
            relay: Arc::clone(&relay),
            service_name: context.info.name.clone(),
            started_at: context.info.started_at,
        };
        let grpc = tonic::transport::Server::builder()
            .add_service(SipServiceServer::with_interceptor(
                control,
                RequireToken(config.grpc_token.clone()),
            ))
            .serve_with_incoming_shutdown(
                TcpListenerStream::new(grpc_listener),
                stopped(stop_rx.clone()),
            );
        let admin = axum::serve(
            admin_listener,
            admin::router(AdminState {
                metrics: metrics.clone(),
                events: context.events.clone(),
                storage: context.storage.clone(),
            }),
        )
        .with_graceful_shutdown(stopped(stop_rx.clone()));

        let supervised = Arc::clone(&relay);
        let registrations =
            metrics.register_gauge("voip_registrations_active", "Phones currently registered");
        let housekeeping = housekeeping(
            location,
            legs,
            attempts,
            Arc::clone(&calls),
            registrations,
            stop_rx,
        );
        let tasks = vec![
            tokio::spawn(async move {
                if let Err(error) = grpc.await {
                    error!(%error, "gRPC server failed");
                }
            }),
            tokio::spawn(async move {
                if let Err(error) = admin.await {
                    error!(%error, "administration server failed");
                }
            }),
            tokio::spawn(async move { supervised.supervise().await }),
            tokio::spawn(housekeeping),
        ];

        let sip_stop = peer.shutdown_handle();
        let sip_task = tokio::spawn(async move {
            if let Err(error) = peer.run().await {
                error!(%error, "SIP stack failed");
            }
        });

        info!(
            sip = %config.bind_addr,
            advertised = %config.advertised_addr,
            domain = config.domain,
            grpc = %grpc_addr,
            admin = %admin_addr,
            "signalling service ready"
        );
        Ok(Self {
            engine,
            relay,
            calls,
            writers,
            sip_stop,
            stop_tx,
            sip_task,
            tasks,
            grpc_addr,
            admin_addr,
        })
    }

    /// Address of the gRPC control interface.
    pub fn grpc_addr(&self) -> SocketAddr {
        self.grpc_addr
    }

    /// Address of `/health` and `/metrics`.
    pub fn admin_addr(&self) -> SocketAddr {
        self.admin_addr
    }

    /// Resolve if the SIP stack stops by itself, which is always a failure.
    pub async fn failed(&mut self) {
        let _ = (&mut self.sip_task).await;
    }

    /// Hang up the calls, then stop everything in order.
    pub async fn shut_down(self) {
        self.engine.shut_down(STOP_TIMEOUT).await;
        self.relay.stop();
        self.sip_stop.shutdown();
        if !self.sip_task.is_finished() && time::timeout(STOP_TIMEOUT, self.sip_task).await.is_err()
        {
            warn!("the SIP stack did not stop in time");
        }
        self.stop_tx.send_replace(true);
        self.calls.close();
        self.writers.finish(STOP_TIMEOUT).await;
        for mut task in self.tasks {
            // A client that keeps its event stream open would hold the gRPC
            // server for ever.
            if time::timeout(Duration::from_secs(1), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        info!("signalling service stopped");
    }
}

async fn bind(variable: &str, addr: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(addr)
        .await
        .map_err(|e| VoipError::Config(format!("{variable}: cannot listen on {addr}: {e}")))
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    while !*stop.borrow_and_update() {
        if stop.changed().await.is_err() {
            return;
        }
    }
}

fn stack_config(config: &SipConfig) -> Config {
    // The stack gives up on unanswered calls by itself: leave it more time
    // than the engine, which knows what to tell the caller.
    let setup_timeout = config.ring_timeout * 2 + Duration::from_secs(60);
    Config::lan_pbx("voip-signalling", config.bind_addr, config.advertised_addr)
        .with_media_ports(config.rtp_port_min, config.rtp_port_max)
        .with_setup_teardown_timeout_secs(setup_timeout.as_secs())
        .with_active_call_media_idle_timeout_secs(config.media_idle_timeout.as_secs())
}

async fn housekeeping(
    location: Arc<LocationService>,
    legs: Arc<LegRouter>,
    attempts: Arc<AttemptLimiter>,
    calls: Arc<Calls>,
    registrations: prometheus::Gauge,
    stop: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(HOUSEKEEPING_INTERVAL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let stop = stopped(stop);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                for binding in location.purge_expired() {
                    info!(user = binding.user, "registration expired");
                    calls.announce(Notice::Registration(EventType::RegistrationExpired, binding));
                }
                registrations.set(location.all().len() as f64);
                legs.purge();
                attempts.purge();
            }
            () = &mut stop => break,
        }
    }
}
