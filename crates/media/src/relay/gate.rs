use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// A phone that changes port stops using the former one.
const SWITCH_DELAY: Duration = Duration::from_millis(500);

/// Decides whose packets are accepted.
///
/// A phone behind a router does not know the address its packets seem to come
/// from: the first packet tells it. But only an address related to the call is
/// believed, or anybody could listen by sending one packet to each port.
#[derive(Debug)]
pub(super) struct Gate {
    /// Where the signalling of the phone comes from.
    signalling_ip: IpAddr,
    /// Where the phone says it is.
    announced: Option<SocketAddr>,
    source: Option<(SocketAddr, Instant)>,
}

/// What to do with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    Known,
    /// The phone is at this new address.
    Moved,
    Stranger,
}

impl Gate {
    pub fn new(signalling_ip: IpAddr) -> Self {
        Self {
            signalling_ip,
            announced: None,
            source: None,
        }
    }

    /// The phone announced where it is. Returns the address to use.
    pub fn announce(&mut self, address: SocketAddr) -> SocketAddr {
        if self.announced != Some(address) {
            self.announced = Some(address);
            self.source = None;
        }
        self.source.map_or(address, |(source, _)| source)
    }

    /// Judge a packet by the address it comes from.
    pub fn check(&self, from: SocketAddr, now: Instant) -> Admission {
        match self.source {
            Some((source, _)) if source == from => Admission::Known,
            Some((_, last)) if now.duration_since(last) < SWITCH_DELAY => Admission::Stranger,
            _ => {
                let ip = from.ip();
                let related = ip == self.signalling_ip
                    || self.announced.is_some_and(|address| address.ip() == ip);
                if related {
                    Admission::Moved
                } else {
                    Admission::Stranger
                }
            }
        }
    }

    /// Note that a valid packet came from this address.
    pub fn accept(&mut self, from: SocketAddr, now: Instant) {
        self.source = Some((from, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_addresses_related_to_the_call_are_accepted() {
        let (mut gate, now) = (Gate::new([203, 0, 113, 7].into()), Instant::now());
        gate.announce(address("192.168.1.5:4000"));
        let check = |gate: &Gate, from| gate.check(address(from), now);
        assert_eq!(check(&gate, "198.51.100.1:4000"), Admission::Stranger);
        assert_eq!(check(&gate, "192.168.1.5:4000"), Admission::Moved);
        assert_eq!(check(&gate, "203.0.113.7:61000"), Admission::Moved);
    }

    #[test]
    fn a_talking_phone_is_not_replaced() {
        let (mut gate, now) = (Gate::new([203, 0, 113, 7].into()), Instant::now());
        let (phone, other) = (address("203.0.113.7:61000"), address("203.0.113.7:61002"));
        gate.accept(phone, now);
        assert_eq!(gate.check(phone, now), Admission::Known);
        assert_eq!(gate.check(other, now), Admission::Stranger);
        assert_eq!(gate.check(other, now + SWITCH_DELAY), Admission::Moved);
    }

    #[test]
    fn a_new_announcement_replaces_the_source() {
        let mut gate = Gate::new([203, 0, 113, 7].into());
        let (first, second) = (address("192.0.2.1:4000"), address("192.0.2.1:5000"));
        assert_eq!(gate.announce(first), first);
        let source = address("203.0.113.7:61000");
        gate.accept(source, Instant::now());
        // Repeated in a change that is not about the address.
        assert_eq!(gate.announce(first), source);
        assert_eq!(gate.announce(second), second);
        assert_eq!(gate.check(second, Instant::now()), Admission::Moved);
    }
}
