//! Carries the audio between two phones, which never see each other's
//! address.
//!
//! | File      | Role                                                      |
//! |-----------|-----------------------------------------------------------|
//! | `ports`   | The UDP ports, lent to the calls                          |
//! | `leg`     | The audio of one phone, and what is told of it at the end |
//! | `gate`    | Which senders are let in                                  |
//! | `route`   | What to do with each codec: forward, convert or drop      |
//! | `forward` | The path of each packet, from one phone to the other      |

mod forward;
mod gate;
mod leg;
mod ports;
mod route;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::ops::RangeInclusive;

pub use crate::negotiation::Encryption;
pub use leg::{LegReport, MediaLeg};

use ports::PortPool;

/// Network settings of the relay.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub bind_ip: IpAddr,
    /// Address the phones can reach.
    pub advertised_ip: IpAddr,
    /// Two ports are used by each phone in a call.
    pub ports: RangeInclusive<u16>,
}

/// Opens the sockets of the calls.
pub struct MediaRelay {
    advertised_ip: IpAddr,
    ports: PortPool,
}

impl MediaRelay {
    pub fn new(config: RelayConfig) -> Self {
        Self {
            advertised_ip: config.advertised_ip,
            ports: PortPool::new(config.bind_ip, config.ports),
        }
    }

    /// Prepare the audio of one phone, whose signalling comes from
    /// `signalling_ip`. The sockets close when the leg is dropped.
    pub async fn open(
        &self,
        signalling_ip: IpAddr,
        encryption: Encryption,
    ) -> io::Result<MediaLeg> {
        let sockets = self.ports.open().await?;
        let port = sockets.audio.local_addr()?.port();
        let address = SocketAddr::new(self.advertised_ip, port);
        Ok(MediaLeg::start(sockets, address, signalling_ip, encryption))
    }
}
