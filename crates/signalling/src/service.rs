use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_stream::wrappers::TcpListenerStream;
use tracing::{error, info, warn};

use voip_common::proto::sip::sip_service_server::SipServiceServer;
use voip_common::service_token::RequireToken;
use voip_common::{Result, ServiceContext, VoipError};
use voip_core::ports::Observer;
use voip_core::usecases::calls::{CallRegistry, CallRules, CallService, CallTools};
use voip_core::usecases::{AttemptLimiter, PhoneBook};
use voip_media::{MediaRelay, RelayConfig};
use voip_sip::transaction::Timers;
use voip_sip::transport::{self, TlsListener, TransportConfig};
use voip_sip::{Endpoint, EndpointConfig};

use crate::adapters::accounts::Accounts;
use crate::adapters::grpc::ControlApi;
use crate::adapters::http_admin::{self, AdminState};
use crate::adapters::media::RelayGateway;
use crate::adapters::observers::{Broadcast, CallJournal, CallMetrics, EventPublisher, Observers};
use crate::adapters::sip::{IdentityCheck, Registrar, SipLines, SipServer};
use crate::config::SipConfig;
use crate::housekeeping::Housekeeping;

/// Name shown to the phones.
const USER_AGENT: &str = concat!("voip-signalling/", env!("CARGO_PKG_VERSION"));
/// Time given to each step of an orderly stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// A running signalling service.
pub struct SignallingService {
    calls: Arc<CallService>,
    endpoint: Endpoint,
    records: Records,
    stop: watch::Sender<bool>,
    sip_server: JoinHandle<()>,
    /// gRPC, administration and housekeeping.
    tasks: Vec<JoinHandle<()>>,
    grpc_addr: SocketAddr,
    admin_addr: SocketAddr,
}

/// Observers that write to a backend, and must finish before the service stops.
struct Records {
    journal: Option<Arc<CallJournal>>,
    publisher: Option<Arc<EventPublisher>>,
}

impl SignallingService {
    /// Open the sockets and start serving.
    pub async fn start(config: SipConfig, context: &ServiceContext) -> Result<Self> {
        let metrics = &context.metrics;
        let grpc_listener = bind("GRPC_BIND_ADDR", config.grpc_addr).await?;
        let admin_listener = bind("ADMIN_BIND_ADDR", config.admin_addr).await?;
        let (grpc_addr, admin_addr) = (grpc_listener.local_addr()?, admin_listener.local_addr()?);
        let (endpoint, incoming) = open_endpoint(&config).await?;
        let sip_addr = endpoint.transport().advertised(voip_sip::Protocol::Udp);

        // Whom to tell what happens.
        let node = sip_addr.to_string();
        close_interrupted_calls(context, &node).await?;
        let notices = Arc::new(Broadcast::default());
        let (observers, records) = observers(context, node, Arc::clone(&notices))?;

        // The rules, plugged into the real world.
        if config.accounts.is_empty() && context.storage.is_none() {
            warn!("no account can register: set SIP_ACCOUNTS or DATABASE_URL");
        }
        let home = config.home();
        let accounts = Arc::new(Accounts::new(
            &config.domain,
            &config.accounts,
            context.storage.clone(),
        ));
        let phones = Arc::new(PhoneBook::new(Arc::clone(&observers)));
        let registry = Arc::new(CallRegistry::new(observers));
        let relay = MediaRelay::new(RelayConfig {
            bind_ip: config.bind_addr.ip(),
            advertised_ip: config.advertised_ip,
            ports: config.rtp_port_min..=config.rtp_port_max,
        });
        let calls = CallService::new(
            CallRules {
                ring_timeout: config.ring_timeout,
                max_duration: config.max_call_duration,
                silence_timeout: config.media_idle_timeout,
            },
            home.clone(),
            CallTools {
                lines: Arc::new(SipLines::new(endpoint.clone(), home.clone())),
                media: Arc::new(RelayGateway::new(relay, config.media_encryption)),
                accounts: Arc::clone(&accounts) as _,
                phones: Arc::clone(&phones),
                registry: Arc::clone(&registry),
            },
        );

        // Those who ask something: the phones, then the other services.
        let attempts = Arc::new(AttemptLimiter::new(
            config.auth_max_failures,
            config.auth_block,
        ));
        let identity = Arc::new(IdentityCheck::new(
            &config.domain,
            accounts,
            Arc::clone(&attempts),
        ));
        let registrar = Registrar::new(
            Arc::clone(&identity),
            Arc::clone(&phones),
            home.clone(),
            config.max_expires,
            metrics,
        )?;
        let sip_server = SipServer::new(
            registrar,
            Arc::clone(&identity),
            Arc::clone(&calls),
            home.clone(),
        );
        let control = ControlApi {
            calls: Arc::clone(&calls),
            registry,
            phones: Arc::clone(&phones),
            notices,
            home,
            service_name: context.info.name.clone(),
            started_at: context.info.started_at,
        };
        let housekeeping = Housekeeping::new(phones, attempts, identity, metrics)?;

        let (stop, stopping) = watch::channel(false);
        let grpc = tonic::transport::Server::builder()
            .add_service(SipServiceServer::with_interceptor(
                control,
                RequireToken(config.grpc_token.clone()),
            ))
            .serve_with_incoming_shutdown(
                TcpListenerStream::new(grpc_listener),
                stopped(stopping.clone()),
            );
        let admin = axum::serve(
            admin_listener,
            http_admin::router(AdminState {
                metrics: metrics.clone(),
                events: context.events.clone(),
                storage: context.storage.clone(),
            }),
        )
        .with_graceful_shutdown(stopped(stopping.clone()));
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
            tokio::spawn(housekeeping.run(stopped(stopping))),
        ];

        info!(
            sip = %config.bind_addr,
            tls = config.tls.as_ref().map(|tls| tls.bind_addr.to_string()),
            advertised = %sip_addr,
            domain = config.domain,
            grpc = %grpc_addr,
            admin = %admin_addr,
            "signalling service ready"
        );
        Ok(Self {
            calls,
            endpoint,
            records,
            stop,
            sip_server: tokio::spawn(sip_server.run(incoming)),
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

    /// Address written in the SIP messages for the phones that use `protocol`.
    pub fn sip_addr(&self, protocol: voip_sip::Protocol) -> SocketAddr {
        self.endpoint.transport().advertised(protocol)
    }

    /// Resolve if the SIP stack stops by itself, which is always a failure.
    pub async fn failed(&mut self) {
        let _ = (&mut self.sip_server).await;
    }

    /// Hang up the calls, then stop everything in order.
    pub async fn shut_down(self) {
        self.calls.shut_down(STOP_TIMEOUT).await;
        self.endpoint.stop();
        if !self.sip_server.is_finished() && timeout(STOP_TIMEOUT, self.sip_server).await.is_err() {
            warn!("the SIP stack did not stop in time");
        }
        self.stop.send_replace(true);
        if let Some(journal) = &self.records.journal {
            journal.finish(STOP_TIMEOUT).await;
        }
        if let Some(publisher) = &self.records.publisher {
            publisher.finish(STOP_TIMEOUT).await;
        }
        for mut task in self.tasks {
            // A client that keeps its event stream open would hold the gRPC
            // server for ever.
            if timeout(Duration::from_secs(1), &mut task).await.is_err() {
                task.abort();
            }
        }
        info!("signalling service stopped");
    }
}

/// Open the SIP sockets.
async fn open_endpoint(
    config: &SipConfig,
) -> Result<(Endpoint, tokio::sync::mpsc::Receiver<voip_sip::Incoming>)> {
    let tls = match &config.tls {
        Some(tls) => Some(TlsListener {
            bind: tls.bind_addr,
            server: transport::server_config(&tls.certificate, &tls.key)
                .map_err(|error| VoipError::Config(format!("SIP over TLS: {error}")))?,
        }),
        None => None,
    };
    Endpoint::start(EndpointConfig {
        transport: TransportConfig {
            bind: config.bind_addr,
            advertised_ip: config.advertised_ip,
            tls,
            // Phones on TLS are called through the connection they opened.
            tls_client: None,
        },
        user_agent: USER_AGENT.into(),
        contact_user: None,
        timers: Timers::default(),
    })
    .await
    .map_err(|error| {
        VoipError::Config(format!(
            "the SIP stack could not start on {}: {error}",
            config.bind_addr
        ))
    })
}

/// The previous run of this service may have been killed during calls: nobody
/// else will write that they are over.
async fn close_interrupted_calls(context: &ServiceContext, node: &str) -> Result<()> {
    if let Some(storage) = &context.storage {
        let interrupted = storage.close_interrupted_calls(node).await?;
        if interrupted > 0 {
            warn!(
                interrupted,
                "calls were cut by the previous stop of this service"
            );
        }
    }
    Ok(())
}

/// Everyone who is told what happens, and those of them that write somewhere.
fn observers(
    context: &ServiceContext,
    node: String,
    notices: Arc<Broadcast>,
) -> Result<(Arc<dyn Observer>, Records)> {
    let records = Records {
        journal: context
            .storage
            .clone()
            .map(|storage| CallJournal::new(storage, node, &context.metrics).map(Arc::new))
            .transpose()?,
        publisher: context
            .events
            .clone()
            .map(|events| Arc::new(EventPublisher::new(events, context.info.name.clone()))),
    };
    let mut observers: Vec<Arc<dyn Observer>> =
        vec![Arc::new(CallMetrics::new(&context.metrics)?), notices];
    if let Some(journal) = &records.journal {
        observers.push(Arc::clone(journal) as _);
    }
    if let Some(publisher) = &records.publisher {
        observers.push(Arc::clone(publisher) as _);
    }
    Ok((Arc::new(Observers(observers)), records))
}

async fn bind(variable: &str, addr: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(addr)
        .await
        .map_err(|e| VoipError::Config(format!("{variable}: cannot listen on {addr}: {e}")))
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}
