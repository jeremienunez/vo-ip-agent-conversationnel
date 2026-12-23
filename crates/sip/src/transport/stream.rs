//! TCP and TLS connections.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, warn};

use super::framing::{Frame, Framer};
use super::{Peer, Protocol, Shared, TransportError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Time left to a new connection to send its first message.
const FIRST_MESSAGE_TIMEOUT: Duration = Duration::from_secs(10);
/// A registered phone speaks more often than this.
const IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 3600);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Messages waiting to be written on one connection.
const QUEUE: usize = 256;

/// Accept connections until the endpoint stops, over TLS when `tls` is given.
pub(super) async fn accept(
    shared: Arc<Shared>,
    listener: TcpListener,
    tls: Option<Arc<ServerConfig>>,
) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = shared.stop.cancelled() => return,
        };
        let (stream, address) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                // Typically too many open files: let some of them close.
                warn!(%error, "connection not accepted");
                sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if !shared.pace.allows(address.ip()) {
            continue;
        }
        let Some(place) = shared.places.take(address.ip()) else {
            debug!(%address, "too many connections, one was refused");
            continue;
        };
        let (shared, tls) = (Arc::clone(&shared), tls.clone());
        tokio::spawn(async move {
            serve(shared, stream, address, tls).await;
            drop(place);
        });
    }
}

async fn serve(
    shared: Arc<Shared>,
    stream: TcpStream,
    address: SocketAddr,
    tls: Option<Arc<ServerConfig>>,
) {
    let _ = stream.set_nodelay(true);
    let Some(config) = tls else {
        let peer = Peer {
            protocol: Protocol::Tcp,
            address,
        };
        let queue = register(&shared, peer);
        return run(shared, stream, peer, queue, FIRST_MESSAGE_TIMEOUT).await;
    };
    let peer = Peer {
        protocol: Protocol::Tls,
        address,
    };
    match timeout(
        FIRST_MESSAGE_TIMEOUT,
        TlsAcceptor::from(config).accept(stream),
    )
    .await
    {
        Ok(Ok(stream)) => {
            let queue = register(&shared, peer);
            run(shared, stream, peer, queue, FIRST_MESSAGE_TIMEOUT).await;
        }
        Ok(Err(error)) => debug!(%peer, %error, "TLS handshake failed"),
        Err(_) => debug!(%peer, "TLS handshake too slow"),
    }
}

/// Open a connection to `peer`.
pub(super) async fn connect(shared: &Arc<Shared>, peer: Peer) -> Result<(), TransportError> {
    let too_slow = |_| io::Error::from(io::ErrorKind::TimedOut);
    let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(peer.address))
        .await
        .map_err(too_slow)??;
    let _ = stream.set_nodelay(true);
    if peer.protocol == Protocol::Tls {
        let config = shared
            .tls_client
            .clone()
            .ok_or(TransportError::TlsClientDisabled)?;
        let name = ServerName::IpAddress(peer.address.ip().into());
        let handshake = TlsConnector::from(config).connect(name, stream);
        let stream = timeout(CONNECT_TIMEOUT, handshake)
            .await
            .map_err(too_slow)??;
        let queue = register(shared, peer);
        tokio::spawn(run(Arc::clone(shared), stream, peer, queue, IDLE_TIMEOUT));
    } else {
        let queue = register(shared, peer);
        tokio::spawn(run(Arc::clone(shared), stream, peer, queue, IDLE_TIMEOUT));
    }
    Ok(())
}

/// Make the connection available to the senders.
fn register(shared: &Shared, peer: Peer) -> mpsc::Receiver<Arc<[u8]>> {
    let (sender, queue) = mpsc::channel(QUEUE);
    shared.connections.insert(peer, sender);
    queue
}

/// Read and write until one side closes.
async fn run<S>(
    shared: Arc<Shared>,
    stream: S,
    peer: Peer,
    mut queue: mpsc::Receiver<Arc<[u8]>>,
    patience: Duration,
) where
    S: AsyncRead + AsyncWrite + Send + Unpin,
{
    if let Err(error) = exchange(&shared, stream, peer, &mut queue, patience).await {
        debug!(%peer, %error, "connection closed");
    }
    // Another connection may already have taken the place of this one.
    queue.close();
    shared
        .connections
        .remove_if(&peer, |_, sender| sender.is_closed());
}

async fn exchange<S>(
    shared: &Shared,
    mut stream: S,
    peer: Peer,
    queue: &mut mpsc::Receiver<Arc<[u8]>>,
    mut patience: Duration,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Send + Unpin,
{
    let mut framer = Framer::default();
    let mut buffer = vec![0; 8192];
    let idle = sleep(patience);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            read = stream.read(&mut buffer) => {
                let length = read?;
                if length == 0 {
                    return Ok(());
                }
                framer.push(&buffer[..length]);
                while let Some(frame) = framer.next().map_err(|e| io::Error::other(e.0))? {
                    let Frame::Message(message) = frame else {
                        write(&mut stream, b"\r\n").await?;
                        continue;
                    };
                    if !shared.pace.allows(peer.address.ip()) {
                        return Err(io::Error::other("a stranger sends too much"));
                    }
                    match shared.read(&message, peer) {
                        Ok(received) => {
                            // Waiting here slows this sender down, not the others.
                            if shared.received.send(received).await.is_err() {
                                return Ok(());
                            }
                            patience = IDLE_TIMEOUT;
                        }
                        Err(Some(reply)) => write(&mut stream, &reply).await?,
                        Err(None) => {}
                    }
                }
                // The first message, and not the first byte, earns more time.
                if patience == IDLE_TIMEOUT {
                    idle.as_mut().reset(tokio::time::Instant::now() + patience);
                }
            }
            Some(data) = queue.recv() => write(&mut stream, &data).await?,
            () = &mut idle => return Err(io::ErrorKind::TimedOut.into()),
            () = shared.stop.cancelled() => {
                // What was queued before the stop still leaves.
                while let Ok(data) = queue.try_recv() {
                    write(&mut stream, &data).await?;
                }
                return stream.shutdown().await;
            }
        }
    }
}

async fn write<S: AsyncWrite + Unpin>(stream: &mut S, data: &[u8]) -> io::Result<()> {
    timeout(WRITE_TIMEOUT, async {
        stream.write_all(data).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}
