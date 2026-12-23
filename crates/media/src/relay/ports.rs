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

impl Sockets {
    async fn open(ip: IpAddr, port: u16) -> io::Result<Self> {
        Ok(Self {
            audio: UdpSocket::bind((ip, port)).await?,
            reports: UdpSocket::bind((ip, port + 1)).await?,
        })
    }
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
            match Sockets::open(self.ip, port).await {
                // Another call or another program uses one of them.
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
                result => return result,
            }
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
    async fn an_address_that_is_not_ours_is_not_tried_on_every_port() {
        let elsewhere = Ipv4Addr::new(192, 0, 2, 1);
        let pool = PortPool::new(elsewhere.into(), 41_021..=41_100);
        let error = pool.open().await.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AddrNotAvailable);
    }

    #[tokio::test]
    async fn an_empty_range_gives_nothing() {
        let pool = PortPool::new(Ipv4Addr::LOCALHOST.into(), 41_011..=41_012);
        assert!(pool.open().await.is_err());
    }
}
