//! Limits the password attempts on the accounts.
//!
//! Anyone who can reach the server can try passwords as fast as it answers.
//! The credentials of a source that was wrong too often are not looked at any
//! more, for a while.

use std::net::{IpAddr, Ipv6Addr};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use tracing::warn;

/// A whole office can share one public address: a source is given more
/// attempts than one of its phones.
const SOURCE_FACTOR: u32 = 10;
/// Bound on the memory an attacker with many addresses can take.
const MAX_TRACKED: usize = 100_000;

/// What the failures are counted against.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Suspect {
    /// One account tried from one address. Other addresses are not affected,
    /// so nobody can lock a subscriber out from elsewhere.
    Account(IpAddr, String),
    /// An address, whatever the accounts it tries.
    Source(IpAddr),
}

#[derive(Debug, Clone, Copy)]
struct Failures {
    count: u32,
    last: Instant,
}

/// Counts the wrong passwords and decides who has to wait.
#[derive(Debug)]
pub struct AttemptLimiter {
    /// Zero disables the limit.
    max_failures: u32,
    block: Duration,
    failures: DashMap<Suspect, Failures>,
}

impl AttemptLimiter {
    pub fn new(max_failures: u32, block: Duration) -> Self {
        Self {
            max_failures,
            block,
            failures: DashMap::new(),
        }
    }

    /// Time left before `source` may try `account` again.
    pub fn blocked(&self, source: IpAddr, account: Option<&str>) -> Option<Duration> {
        self.blocked_at(source, account, Instant::now())
    }

    /// `source` gave a wrong password for `account`. Returns the time to wait
    /// when it had no attempt left: other passwords were being checked at the
    /// same time, and it must not learn that this one is wrong.
    pub fn failed(&self, source: IpAddr, account: &str) -> Option<Duration> {
        self.failed_at(source, account, Instant::now())
    }

    fn blocked_at(&self, source: IpAddr, account: Option<&str>, now: Instant) -> Option<Duration> {
        suspects(source, account)
            .filter_map(|suspect| {
                let failures = *self.failures.get(&suspect)?;
                let left = self.block.checked_sub(now.duration_since(failures.last))?;
                (failures.count >= self.limit_of(&suspect) && !left.is_zero()).then_some(left)
            })
            .max()
    }

    fn failed_at(&self, source: IpAddr, account: &str, now: Instant) -> Option<Duration> {
        if self.max_failures == 0 {
            return None;
        }
        let mut too_late = false;
        if self.failures.len() >= MAX_TRACKED {
            self.purge_at(now);
        }
        for suspect in suspects(source, Some(account)) {
            if self.failures.len() >= MAX_TRACKED && !self.failures.contains_key(&suspect) {
                continue;
            }
            let limit = self.limit_of(&suspect);
            let count = {
                let mut failures = self.failures.entry(suspect).or_insert(Failures {
                    count: 0,
                    last: now,
                });
                if now.duration_since(failures.last) >= self.block {
                    failures.count = 0;
                }
                failures.count += 1;
                failures.last = now;
                failures.count
            };
            if count == limit {
                warn!(
                    source_ip = %source,
                    user = account,
                    block_secs = self.block.as_secs(),
                    "too many wrong SIP passwords, source blocked"
                );
            }
            too_late |= count > limit;
        }
        too_late.then_some(self.block)
    }

    /// A phone that finally gives the right password was not an attacker: its
    /// failures are forgotten, those of its neighbours are not.
    pub fn succeeded(&self, source: IpAddr, account: &str) {
        let account = Suspect::Account(network(source), account.to_string());
        let Some((_, forgiven)) = self.failures.remove(&account) else {
            return;
        };
        if let Some(mut failures) = self.failures.get_mut(&Suspect::Source(network(source))) {
            failures.count = failures.count.saturating_sub(forgiven.count);
        }
    }

    /// Forget the failures that no longer count.
    pub fn purge(&self) {
        self.purge_at(Instant::now());
    }

    fn purge_at(&self, now: Instant) {
        self.failures
            .retain(|_, failures| now.duration_since(failures.last) < self.block);
    }

    fn limit_of(&self, suspect: &Suspect) -> u32 {
        match suspect {
            Suspect::Account(..) => self.max_failures,
            Suspect::Source(_) => self.max_failures.saturating_mul(SOURCE_FACTOR),
        }
    }
}

fn suspects(source: IpAddr, account: Option<&str>) -> impl Iterator<Item = Suspect> {
    let source = network(source);
    account
        .map(|account| Suspect::Account(source, account.to_string()))
        .into_iter()
        .chain([Suspect::Source(source)])
}

/// An IPv6 subscriber owns a whole /64: changing address inside it is free.
fn network(source: IpAddr) -> IpAddr {
    match source.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !u128::from(u64::MAX)).into(),
        ip => ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: Duration = Duration::from_secs(60);

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([192, 0, 2, last])
    }

    fn fail(limiter: &AttemptLimiter, times: u32, source: IpAddr, account: &str, now: Instant) {
        for _ in 0..times {
            limiter.failed_at(source, account, now);
        }
    }

    #[test]
    fn an_account_is_blocked_only_for_the_address_that_fails() {
        let (limiter, now) = (AttemptLimiter::new(3, BLOCK), Instant::now());
        fail(&limiter, 2, ip(1), "alice", now);
        assert_eq!(limiter.blocked_at(ip(1), Some("alice"), now), None);
        fail(&limiter, 1, ip(1), "alice", now);
        assert_eq!(limiter.blocked_at(ip(1), Some("alice"), now), Some(BLOCK));
        assert_eq!(limiter.blocked_at(ip(1), Some("bob"), now), None);
        assert_eq!(limiter.blocked_at(ip(2), Some("alice"), now), None);
    }

    /// They were all allowed before the first one was found wrong.
    #[test]
    fn attempts_made_together_are_judged_one_after_the_other() {
        let (limiter, now) = (AttemptLimiter::new(3, BLOCK), Instant::now());
        let verdicts = [(); 5].map(|()| limiter.failed_at(ip(1), "alice", now));
        assert_eq!(verdicts, [None, None, None, Some(BLOCK), Some(BLOCK)]);
    }

    #[test]
    fn the_block_ends_and_the_count_starts_again() {
        let (limiter, now) = (AttemptLimiter::new(3, BLOCK), Instant::now());
        fail(&limiter, 3, ip(1), "alice", now);
        let later = now + BLOCK;
        assert_eq!(limiter.blocked_at(ip(1), Some("alice"), later), None);
        fail(&limiter, 1, ip(1), "alice", later);
        assert_eq!(limiter.blocked_at(ip(1), Some("alice"), later), None);
    }

    #[test]
    fn trying_many_accounts_blocks_the_address() {
        let (limiter, now) = (AttemptLimiter::new(1, BLOCK), Instant::now());
        for index in 0..SOURCE_FACTOR {
            limiter.failed_at(ip(1), &format!("user{index}"), now);
        }
        assert!(limiter
            .blocked_at(ip(1), Some("never-tried"), now)
            .is_some());
        assert!(limiter.blocked_at(ip(1), None, now).is_some());
        assert_eq!(limiter.blocked_at(ip(2), None, now), None);
    }

    #[test]
    fn a_success_forgives_the_phone_and_not_its_neighbours() {
        let (limiter, now) = (AttemptLimiter::new(2, BLOCK), Instant::now());
        // An office whose phones all miss once, then register: it never adds up.
        for index in 0..100 {
            let user = format!("user{index}");
            fail(&limiter, 1, ip(1), &user, now);
            limiter.succeeded(ip(1), &user);
        }
        assert_eq!(limiter.blocked_at(ip(1), Some("user0"), now), None);

        // Owning one account does not erase the attempts on another.
        fail(&limiter, 2, ip(1), "alice", now);
        limiter.succeeded(ip(1), "mallory");
        assert!(limiter.blocked_at(ip(1), Some("alice"), now).is_some());
    }

    #[test]
    fn addresses_of_one_ipv6_network_count_together() {
        let (limiter, now) = (AttemptLimiter::new(2, BLOCK), Instant::now());
        let address = |text: &str| text.parse::<IpAddr>().unwrap();
        fail(&limiter, 1, address("2001:db8::1"), "alice", now);
        fail(&limiter, 1, address("2001:db8::2"), "alice", now);
        let blocked = |source| limiter.blocked_at(address(source), Some("alice"), now);
        assert!(blocked("2001:db8::3").is_some());
        assert!(blocked("2001:db8:0:1::3").is_none());
    }

    #[test]
    fn zero_disables_the_limit_and_old_failures_are_forgotten() {
        let (disabled, now) = (AttemptLimiter::new(0, BLOCK), Instant::now());
        fail(&disabled, 50, ip(1), "alice", now);
        assert_eq!(disabled.blocked_at(ip(1), Some("alice"), now), None);
        assert!(disabled.failures.is_empty());

        let limiter = AttemptLimiter::new(3, BLOCK);
        fail(&limiter, 3, ip(1), "alice", now);
        limiter.purge_at(now + BLOCK);
        assert!(limiter.failures.is_empty());
    }
}
