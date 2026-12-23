//! Shares out the connections, so that one address cannot take them all.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;

use parking_lot::Mutex;
use tracing::warn;

/// The connections that may be open at the same time.
pub(super) struct Places {
    total: usize,
    per_source: usize,
    taken: Mutex<Taken>,
}

#[derive(Default)]
struct Taken {
    total: usize,
    by_source: HashMap<IpAddr, usize>,
}

/// The right to hold one connection, given back when it is dropped.
pub(super) struct Place {
    places: Arc<Places>,
    source: IpAddr,
}

impl Places {
    pub fn new(total: usize, per_source: usize) -> Arc<Self> {
        Arc::new(Self {
            total,
            per_source,
            taken: Mutex::default(),
        })
    }

    /// `None` when there is no place left for `address`.
    pub fn take(self: &Arc<Self>, address: IpAddr) -> Option<Place> {
        let source = network(address);
        let mut taken = self.taken.lock();
        let held = taken.by_source.get(&source).copied().unwrap_or_default();
        if taken.total == self.total || held == self.per_source {
            return None;
        }
        taken.total += 1;
        taken.by_source.insert(source, held + 1);
        // Said once, and not at each refusal: the log must not fill up.
        if taken.total == self.total {
            warn!(connections = self.total, "no more connections are accepted");
        } else if held + 1 == self.per_source {
            warn!(
                %source,
                connections = self.per_source,
                "an address holds all the connections it is allowed to"
            );
        }
        Some(Place {
            places: Arc::clone(self),
            source,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut taken = self.places.taken.lock();
        taken.total -= 1;
        if let Some(held) = taken.by_source.get_mut(&self.source) {
            *held -= 1;
            if *held == 0 {
                taken.by_source.remove(&self.source);
            }
        }
    }
}

/// An IPv6 subscriber owns a whole /64: changing address inside it is free.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !u128::from(u64::MAX)).into(),
        ip => ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn an_address_has_a_share_and_gives_it_back() {
        let places = Places::new(3, 2);
        let [first, _second] = [(); 2].map(|()| places.take(ip("192.0.2.1")).unwrap());
        assert!(places.take(ip("192.0.2.1")).is_none());
        let _other = places.take(ip("192.0.2.2")).unwrap();
        assert!(
            places.take(ip("192.0.2.3")).is_none(),
            "everything is taken"
        );

        drop(first);
        assert!(places.take(ip("192.0.2.1")).is_some());
    }

    #[test]
    fn nothing_is_remembered_of_those_who_left() {
        let places = Places::new(3, 2);
        drop(places.take(ip("192.0.2.1")));
        let taken = places.taken.lock();
        assert!(taken.by_source.is_empty() && taken.total == 0);
    }

    #[test]
    fn the_addresses_of_an_ipv6_network_share_their_places() {
        let places = Places::new(9, 1);
        let _held = places.take(ip("2001:db8::1")).unwrap();
        assert!(places.take(ip("2001:db8::2")).is_none());
        assert!(places.take(ip("2001:db8:0:1::1")).is_some());
    }
}
