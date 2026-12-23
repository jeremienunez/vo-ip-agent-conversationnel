//! Moves SIP messages over the network. Knows nothing about calls.
//!
//! | File      | Role                              |
//! |-----------|-----------------------------------|
//! | `udp`     | One datagram, one message         |
//! | `stream`  | TCP and TLS connections           |
//! | `framing` | Find the messages in a TCP stream |
//! | `places`  | How many connections, and whose   |
//! | `pace`    | How many messages of strangers    |
//! | `tls`     | Certificates                      |

mod framing;
mod pace;
mod places;
mod stream;
mod tls;
mod udp;

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use dashmap::DashMap;
use thiserror::Error;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use tokio_rustls::rustls;
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::message::{Message, Params, Via};
use pace::Pace;
use places::Places;

pub use tls::{server_config, trusting_client_config, TlsError};

/// Messages waiting to be handled. Beyond, UDP datagrams are dropped (phones
/// send them again) and TCP connections are read more slowly.
const BACKLOG: usize = 4096;
/// Connections accepted at the same time.
const MAX_CONNECTIONS: usize = 8192;
/// And from the same address. The phones of an office often share one.
const MAX_CONNECTIONS_PER_SOURCE: usize = 1024;

/// Ports tried when any will do: one that is free for UDP can be taken for
/// TCP.
const PORT_ATTEMPTS: u32 = 16;

/// How a message travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Protocol {
    Udp,
    Tcp,
    Tls,
}

impl Protocol {
    /// Name used in `Via`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Udp => "UDP",
            Self::Tcp => "TCP",
            Self::Tls => "TLS",
        }
    }

    /// Whether the network delivers, or says that it could not.
    pub const fn is_reliable(self) -> bool {
        !matches!(self, Self::Udp)
    }

    /// Read a `transport=` parameter. Its absence means UDP.
    pub fn from_param(params: &Params) -> Option<Self> {
        match params.get("transport") {
            None => Some(Self::Udp),
            Some(name) if name.eq_ignore_ascii_case("udp") => Some(Self::Udp),
            Some(name) if name.eq_ignore_ascii_case("tcp") => Some(Self::Tcp),
            Some(name) if name.eq_ignore_ascii_case("tls") => Some(Self::Tls),
            Some(_) => None,
        }
    }
}

/// The other end of an exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Peer {
    pub protocol: Protocol,
    pub address: SocketAddr,
}

impl fmt::Display for Peer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.protocol.as_str())
    }
}

/// Where to listen and how to present this server.
#[derive(Clone)]
pub struct TransportConfig {
    /// UDP and TCP address. Port 0 picks a free one.
    pub bind: SocketAddr,
    /// Address the other parties can reach.
    pub advertised_ip: IpAddr,
    /// SIP over TLS, when a certificate is available.
    pub tls: Option<TlsListener>,
    /// Trust used to open TLS connections. Without it, TLS is only spoken on
    /// the connections opened by the phones.
    pub tls_client: Option<Arc<rustls::ClientConfig>>,
}

/// SIP over TLS settings.
#[derive(Clone)]
pub struct TlsListener {
    pub bind: SocketAddr,
    pub server: Arc<rustls::ServerConfig>,
}

/// Why a message did not leave.
#[derive(Debug, Error)]
pub enum TransportError {
    #[error("no open connection to {0}")]
    NotConnected(Peer),
    #[error("{0} does not read what it is sent")]
    Congested(Peer),
    #[error("TLS connections cannot be opened from here")]
    TlsClientDisabled,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A message and where it came from.
#[derive(Debug)]
pub struct Received {
    pub message: Message,
    pub peer: Peer,
}

/// Every socket of a SIP endpoint. Cheap to clone.
#[derive(Clone)]
pub struct Transport {
    shared: Arc<Shared>,
}

struct Shared {
    udp: UdpSocket,
    /// Queue of the messages to write on each open connection.
    connections: DashMap<Peer, mpsc::Sender<Arc<[u8]>>>,
    places: Arc<Places>,
    pace: Pace,
    received: mpsc::Sender<Received>,
    tls_client: Option<Arc<rustls::ClientConfig>>,
    advertised: SocketAddr,
    advertised_tls: Option<SocketAddr>,
    stop: CancellationToken,
}

impl Transport {
    /// Open the sockets. The messages arrive in the returned channel.
    pub async fn bind(config: TransportConfig) -> io::Result<(Self, mpsc::Receiver<Received>)> {
        let (udp, tcp) = bind_both(config.bind).await?;
        udp::enlarge_buffer(&udp);
        let port = udp.local_addr()?.port();
        let tls = match config.tls {
            Some(tls) => Some((TcpListener::bind(tls.bind).await?, tls.server)),
            None => None,
        };
        let advertised_tls = match &tls {
            Some((listener, _)) => Some(SocketAddr::new(
                config.advertised_ip,
                listener.local_addr()?.port(),
            )),
            None => None,
        };

        let (received_tx, received_rx) = mpsc::channel(BACKLOG);
        let shared = Arc::new(Shared {
            udp,
            connections: DashMap::new(),
            places: Places::new(MAX_CONNECTIONS, MAX_CONNECTIONS_PER_SOURCE),
            pace: Pace::new(),
            received: received_tx,
            tls_client: config.tls_client,
            advertised: SocketAddr::new(config.advertised_ip, port),
            advertised_tls,
            stop: CancellationToken::new(),
        });
        tokio::spawn(udp::receive(Arc::clone(&shared)));
        tokio::spawn(stream::accept(Arc::clone(&shared), tcp, None));
        if let Some((listener, server)) = tls {
            tokio::spawn(stream::accept(Arc::clone(&shared), listener, Some(server)));
        }
        Ok((Self { shared }, received_rx))
    }

    /// Address at which this endpoint is reachable over `protocol`.
    pub fn advertised(&self, protocol: Protocol) -> SocketAddr {
        match (protocol, self.shared.advertised_tls) {
            (Protocol::Tls, Some(address)) => address,
            _ => self.shared.advertised,
        }
    }

    /// Hop to add to a request about to leave.
    pub fn via(&self, protocol: Protocol, branch: &str) -> Via {
        let address = self.advertised(protocol);
        let mut params = Params::default();
        params.set("branch", Some(branch));
        params.set("rport", None);
        Via {
            transport: protocol.as_str().to_string(),
            host: address.ip().to_string(),
            port: Some(address.port()),
            params,
        }
    }

    /// Send a request, opening a connection if there is none.
    pub async fn send(&self, peer: Peer, data: &Arc<[u8]>) -> Result<(), TransportError> {
        self.welcome(peer);
        match self.reply(peer, data).await {
            Err(TransportError::NotConnected(_)) => {
                stream::connect(&self.shared, peer).await?;
                self.reply(peer, data).await
            }
            result => result,
        }
    }

    /// Send a response. The connection of the request is used, never a new
    /// one: a phone does not listen on the port it called from.
    pub async fn reply(&self, peer: Peer, data: &Arc<[u8]>) -> Result<(), TransportError> {
        if peer.protocol == Protocol::Udp {
            self.shared.udp.send_to(data, peer.address).await?;
            return Ok(());
        }
        let connection = self
            .shared
            .connections
            .get(&peer)
            .map(|connection| connection.clone())
            .ok_or(TransportError::NotConnected(peer))?;
        connection
            .try_send(Arc::clone(data))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => TransportError::Congested(peer),
                mpsc::error::TrySendError::Closed(_) => TransportError::NotConnected(peer),
            })
    }

    /// Never ignore what comes from the address of `peer`: someone there proved
    /// who they are.
    pub fn welcome(&self, peer: Peer) {
        self.shared.pace.welcome(peer.address.ip());
    }

    /// Resolves once [`Self::stop`] was called.
    pub async fn stopped(&self) {
        self.shared.stop.cancelled().await;
    }

    /// Close every socket.
    pub fn stop(&self) {
        self.shared.stop.cancel();
    }
}

/// Open the same port for UDP and TCP.
async fn bind_both(address: SocketAddr) -> io::Result<(UdpSocket, TcpListener)> {
    let mut attempts = if address.port() == 0 {
        PORT_ATTEMPTS
    } else {
        1
    };
    loop {
        attempts -= 1;
        let udp = UdpSocket::bind(address).await?;
        match TcpListener::bind(udp.local_addr()?).await {
            Ok(tcp) => return Ok((udp, tcp)),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && attempts > 0 => {}
            Err(error) => return Err(error),
        }
    }
}

impl Shared {
    /// Read a message, and answer by itself the requests that are not valid.
    fn read(&self, data: &[u8], peer: Peer) -> Result<Received, Option<Vec<u8>>> {
        Message::parse(data)
            .map(|message| Received { message, peer })
            .map_err(|error| {
                debug!(%peer, %error, "message refused");
                error.reply.map(|reply| reply.to_bytes())
            })
    }
}

/// An IPv6 subscriber owns a whole /64: changing address inside it is free.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !u128::from(u64::MAX)).into(),
        ip => ip,
    }
}
