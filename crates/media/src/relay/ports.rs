use std::io;
use std::net::IpAddr;
use std::ops::RangeInclusive;

use parking_lot::Mutex;
use rand::Rng;
use tokio::net::UdpSocket;

/// Sockets of one phone.
pub(super) struct Sockets {
    /// RTP, on an even port.
    pub audio: UdpSocket,
    /// RTCP, on the next one.
    pub reports: UdpSocket,
}

/// Hands out the ports in turn, so that the late packets of a call do not
/// reach the next one.
pub(super) struct PortPool {
    ip: IpAddr,
    /// First even port, and number of pairs.
    first: u16,
    pairs: u16,
    next: Mutex<u16>,
}

impl PortPool {
    pub fn new(ip: IpAddr, ports: RangeInclusive<u16>) -> Self {
        let first = ports.start().saturating_add(ports.start() % 2);
        let pairs = (u32::from(*ports.end()) + 1).saturating_sub(u32::from(first)) / 2;
        let pairs = pairs as u16;
        Self {
            ip,
            first,
            pairs,
            next: Mutex::new(rand::thread_rng().gen_range(0..pairs.max(1))),
        }
    }

    /// Open the next free pair of ports.
    pub async fn open(&self) -> io::Result<Sockets> {
        for _ in 0..self.pairs {
            let pair = {
                let mut next = self.next.lock();
                let pair = *next;
                *next = (pair + 1) % self.pairs;
                pair
            };
            let port = self.first + 2 * pair;
            // Another program may use one of them.
            let Ok(audio) = UdpSocket::bind((self.ip, port)).await else {
                continue;
            };
            let Ok(reports) = UdpSocket::bind((self.ip, port + 1)).await else {
                continue;
            };
            return Ok(Sockets { audio, reports });
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "every media port is in use",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn ports_are_given_by_pairs_until_none_is_left() {
        let pool = PortPool::new(Ipv4Addr::LOCALHOST.into(), 41_001..=41_006);
        assert_eq!((pool.first, pool.pairs), (41_002, 2));
        let first = pool.open().await.unwrap();
        let second = pool.open().await.unwrap();
        for sockets in [&first, &second] {
            let port = sockets.audio.local_addr().unwrap().port();
            assert_eq!(port % 2, 0);
            assert_eq!(sockets.reports.local_addr().unwrap().port(), port + 1);
        }
        assert!(pool.open().await.is_err());
        drop(first);
        assert!(pool.open().await.is_ok());
    }

    #[tokio::test]
    async fn an_empty_range_gives_nothing() {
        let pool = PortPool::new(Ipv4Addr::LOCALHOST.into(), 41_011..=41_012);
        assert!(pool.open().await.is_err());
    }
}
