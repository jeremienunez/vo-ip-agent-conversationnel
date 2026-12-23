use std::sync::Arc;
use std::time::Duration;

use socket2::SockRef;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::error::TrySendError;
use tracing::{debug, warn};

use super::{Peer, Protocol, Shared};

const MAX_DATAGRAM: usize = 65_535;
/// Room for the datagrams of a few thousand phones that all speak at once, as
/// after a power cut. The system may grant less.
const BUFFER_SIZE: usize = 4 * 1024 * 1024;

/// Ask the system to keep more datagrams while the previous ones are read.
pub(super) fn enlarge_buffer(socket: &UdpSocket) {
    if let Err(error) = SockRef::from(socket).set_recv_buffer_size(BUFFER_SIZE) {
        debug!(%error, "the reception buffer keeps its size");
    }
}

/// Read the datagrams until the endpoint stops.
pub(super) async fn receive(shared: Arc<Shared>) {
    let mut buffer = vec![0; MAX_DATAGRAM];
    loop {
        let result = tokio::select! {
            result = shared.udp.recv_from(&mut buffer) => result,
            () = shared.stop.cancelled() => return,
        };
        let (length, address) = match result {
            Ok(received) => received,
            Err(error) => {
                debug!(%error, "datagram not received");
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
        };
        let data = &buffer[..length];
        if is_keep_alive(data) || !shared.pace.allows(address.ip()) {
            continue;
        }
        let peer = Peer {
            protocol: Protocol::Udp,
            address,
        };
        match shared.read(data, peer) {
            Ok(received) => match shared.received.try_send(received) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => warn!(%peer, "overloaded, message dropped"),
                Err(TrySendError::Closed(_)) => return,
            },
            Err(Some(reply)) => {
                if let Err(error) = shared.udp.send_to(&reply, address).await {
                    debug!(%peer, %error, "refusal not sent");
                }
            }
            Err(None) => {}
        }
    }
}

/// Phones send blank datagrams to keep the path open through their router.
fn is_keep_alive(data: &[u8]) -> bool {
    data.iter().all(|b| matches!(b, b'\r' | b'\n' | 0 | b' '))
}
