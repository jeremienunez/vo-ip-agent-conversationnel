//! Limits how fast strangers may speak. Reading a message costs much more than
//! ignoring it: a single address could keep everyone else waiting.

use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::time::Instant;
use tracing::warn;

use super::network;

/// Time earned by an address for each message: 200 of them per second.
const COST: Duration = Duration::from_millis(5);
/// Messages that may come at once, as when the phones of an office all wake up.
const BURST: u32 = 2000;
/// How long an address is welcome. A phone proves who it is more often.
const WELCOME: Duration = Duration::from_secs(2 * 3600);
/// The addresses share a table that never grows, whatever they send.
const SLOTS: usize = 1 << 16;
/// The log must not fill up either.
const WARNING_INTERVAL: Duration = Duration::from_secs(60);

/// How much each address has sent lately. Those where a phone proved who it is
/// are not limited: a whole office may be behind them.
pub(super) struct Pace {
    /// Nobody can tell which addresses share a slot.
    hasher: RandomState,
    start: Instant,
    table: Mutex<Table>,
}

/// Moments, in microseconds since the start.
struct Table {
    /// When the messages received so far will be paid for.
    paid_at: Vec<u64>,
    welcome_until: Vec<u64>,
    next_warning: u64,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            hasher: RandomState::new(),
            start: Instant::now(),
            table: Mutex::new(Table {
                // The system only gives the memory of the slots in use.
                paid_at: vec![0; SLOTS],
                welcome_until: vec![0; SLOTS],
                next_warning: 0,
            }),
        }
    }

    /// Whether a message of `address` may be read.
    pub fn allows(&self, address: IpAddr) -> bool {
        let (slot, now) = (self.slot(address), self.now());
        let mut table = self.table.lock();
        if table.welcome_until[slot] > now {
            return true;
        }
        let paid_at = table.paid_at[slot].max(now);
        if paid_at - now < micros(COST * BURST) {
            table.paid_at[slot] = paid_at + micros(COST);
            return true;
        }
        if now >= table.next_warning {
            table.next_warning = now + micros(WARNING_INTERVAL);
            warn!(%address, "an address where nobody is known sends too much, it is ignored");
        }
        false
    }

    /// Someone at `address` proved who they are, or is about to answer us.
    pub fn welcome(&self, address: IpAddr) {
        let (slot, now) = (self.slot(address), self.now());
        self.table.lock().welcome_until[slot] = now + micros(WELCOME);
    }

    fn slot(&self, address: IpAddr) -> usize {
        self.hasher.hash_one(network(address)) as usize % SLOTS
    }

    fn now(&self) -> u64 {
        micros(self.start.elapsed())
    }
}

fn micros(duration: Duration) -> u64 {
    duration.as_micros() as u64
}

#[cfg(test)]
mod tests {
    use tokio::time::advance;

    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// Messages read among `count`.
    fn read(pace: &Pace, address: IpAddr, count: u32) -> u32 {
        (0..count).map(|_| u32::from(pace.allows(address))).sum()
    }

    #[tokio::test(start_paused = true)]
    async fn a_stranger_is_slowed_down_and_not_the_others() {
        let pace = Pace::new();
        assert_eq!(read(&pace, ip("192.0.2.1"), 3 * BURST), BURST);
        assert_eq!(read(&pace, ip("192.0.2.2"), 10), 10);
        advance(Duration::from_secs(1)).await;
        assert_eq!(read(&pace, ip("192.0.2.1"), BURST), 200);
        advance(Duration::from_secs(60)).await;
        assert_eq!(read(&pace, ip("192.0.2.1"), 3 * BURST), BURST);
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_is_welcome_for_a_while() {
        let pace = Pace::new();
        let office = ip("192.0.2.1");
        assert_eq!(read(&pace, office, 3 * BURST), BURST);
        pace.welcome(office);
        assert_eq!(read(&pace, office, 3 * BURST), 3 * BURST);
        advance(WELCOME).await;
        assert_eq!(read(&pace, office, 3 * BURST), BURST);
    }

    #[tokio::test(start_paused = true)]
    async fn the_addresses_of_an_ipv6_network_are_one() {
        let pace = Pace::new();
        assert_eq!(read(&pace, ip("2001:db8::1"), BURST), BURST);
        assert!(!pace.allows(ip("2001:db8::2")));
        assert!(pace.allows(ip("2001:db8:0:1::1")));
    }
}
