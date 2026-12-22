//! Limits the password attempts on SIP accounts.
//!
//! Digest authentication lets anyone who can reach the SIP port try passwords
//! as fast as the server answers. This sits in front of the verification and
//! refuses to check the credentials of a source that was wrong too often.

use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dashmap::DashMap;
use rvoip_sip::{
    DigestAuthenticator, SipAuthDecision, SipAuthService, SipAuthSource, SipIncomingAuthenticator,
    SipTransportSecurityContext,
};
use tracing::warn;

use voip_common::storage::validate_sip_username;

use crate::accounts::Accounts;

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
    fn blocked(&self, source: IpAddr, account: Option<&str>, now: Instant) -> Option<Duration> {
        suspects(source, account)
            .filter_map(|suspect| {
                let failures = *self.failures.get(&suspect)?;
                let left = self.block.checked_sub(now.duration_since(failures.last))?;
                (failures.count >= self.limit_of(&suspect) && !left.is_zero()).then_some(left)
            })
            .max()
    }

    fn failed(&self, source: IpAddr, account: Option<&str>, now: Instant) {
        if self.max_failures == 0 {
            return;
        }
        if self.failures.len() >= MAX_TRACKED {
            self.purge_at(now);
        }
        for suspect in suspects(source, account) {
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
        }
    }

    /// A phone that finally gives the right password was not an attacker: its
    /// failures are forgotten, those of its neighbours are not.
    fn succeeded(&self, source: IpAddr, account: &str) {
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

/// Result of an authentication behind the limiter.
#[derive(Debug)]
pub enum Verdict {
    Checked(SipAuthDecision),
    /// Refused without looking at the password.
    Blocked {
        retry_after: Duration,
    },
}

/// Authentication of the SIP requests, with a limit on the attempts.
pub struct LimitedAuth {
    service: SipAuthService,
    limiter: Arc<AttemptLimiter>,
}

impl LimitedAuth {
    /// Check the credentials of `accounts` for one `realm`.
    pub fn new(realm: &str, accounts: Arc<Accounts>, limiter: Arc<AttemptLimiter>) -> Self {
        Self {
            service: SipAuthService::new().with_digest_provider(realm.to_string(), accounts),
            limiter,
        }
    }
}

#[async_trait]
impl SipIncomingAuthenticator for LimitedAuth {
    type Decision = Verdict;

    async fn authenticate_incoming(
        &self,
        authorization: Option<&str>,
        method: &str,
        request_uri: &str,
        body: Option<&[u8]>,
        source: SipAuthSource,
        is_tls: bool,
    ) -> rvoip_sip::Result<Verdict> {
        // Without the address of the sender there is nobody to count against.
        self.service
            .authenticate_incoming(authorization, method, request_uri, body, source, is_tls)
            .await
            .map(Verdict::Checked)
    }

    async fn authenticate_incoming_with_transport_context(
        &self,
        authorization: Option<&str>,
        method: &str,
        request_uri: &str,
        body: Option<&[u8]>,
        source: SipAuthSource,
        transport: &SipTransportSecurityContext,
    ) -> rvoip_sip::Result<Verdict> {
        let address = crate::sip::source_address(transport).map(|address| address.ip());
        // Only a request that carries credentials is an attempt.
        let attempt = address.zip(authorization).map(|(address, credentials)| {
            let account = DigestAuthenticator::parse_authorization(credentials)
                .ok()
                .map(|credentials| credentials.username)
                .filter(|username| validate_sip_username(username).is_ok());
            (address, account)
        });
        if let Some((address, account)) = &attempt {
            if let Some(retry_after) =
                self.limiter
                    .blocked(*address, account.as_deref(), Instant::now())
            {
                return Ok(Verdict::Blocked { retry_after });
            }
        }
        let decision = self
            .service
            .authenticate_incoming_with_transport_context(
                authorization,
                method,
                request_uri,
                body,
                source,
                transport,
            )
            .await?;
        if let Some((address, account)) = &attempt {
            match (&decision, account) {
                (SipAuthDecision::Authorized(_), Some(account)) => {
                    self.limiter.succeeded(*address, account);
                }
                (SipAuthDecision::Rejected { challenges }, _) if !is_stale(challenges) => {
                    self.limiter
                        .failed(*address, account.as_deref(), Instant::now());
                }
                _ => {}
            }
        }
        Ok(Verdict::Checked(decision))
    }
}

/// Whether the phone only has to answer a newer challenge (RFC 2617 §3.2.1).
/// Its password was not looked at.
fn is_stale(challenges: &[rvoip_sip::SipAuthChallenge]) -> bool {
    challenges
        .iter()
        .any(|challenge| challenge.value.contains("stale=true"))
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
            limiter.failed(source, Some(account), now);
        }
    }

    #[test]
    fn an_account_is_blocked_only_for_the_address_that_fails() {
        let (limiter, now) = (AttemptLimiter::new(3, BLOCK), Instant::now());
        fail(&limiter, 2, ip(1), "alice", now);
        assert_eq!(limiter.blocked(ip(1), Some("alice"), now), None);
        fail(&limiter, 1, ip(1), "alice", now);
        assert_eq!(limiter.blocked(ip(1), Some("alice"), now), Some(BLOCK));
        assert_eq!(limiter.blocked(ip(1), Some("bob"), now), None);
        assert_eq!(limiter.blocked(ip(2), Some("alice"), now), None);
    }

    #[test]
    fn the_block_ends_and_the_count_starts_again() {
        let (limiter, now) = (AttemptLimiter::new(3, BLOCK), Instant::now());
        fail(&limiter, 3, ip(1), "alice", now);
        let later = now + BLOCK;
        assert_eq!(limiter.blocked(ip(1), Some("alice"), later), None);
        fail(&limiter, 1, ip(1), "alice", later);
        assert_eq!(limiter.blocked(ip(1), Some("alice"), later), None);
    }

    #[test]
    fn trying_many_accounts_blocks_the_address() {
        let (limiter, now) = (AttemptLimiter::new(1, BLOCK), Instant::now());
        for index in 0..SOURCE_FACTOR {
            limiter.failed(ip(1), Some(&format!("user{index}")), now);
        }
        assert!(limiter.blocked(ip(1), Some("never-tried"), now).is_some());
        assert!(limiter.blocked(ip(1), None, now).is_some());
        assert_eq!(limiter.blocked(ip(2), None, now), None);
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
        assert_eq!(limiter.blocked(ip(1), Some("user0"), now), None);

        // Owning one account does not erase the attempts on another.
        fail(&limiter, 2, ip(1), "alice", now);
        limiter.succeeded(ip(1), "mallory");
        assert!(limiter.blocked(ip(1), Some("alice"), now).is_some());
    }

    #[test]
    fn addresses_of_one_ipv6_network_count_together() {
        let (limiter, now) = (AttemptLimiter::new(2, BLOCK), Instant::now());
        let address = |text: &str| text.parse::<IpAddr>().unwrap();
        fail(&limiter, 1, address("2001:db8::1"), "alice", now);
        fail(&limiter, 1, address("2001:db8::2"), "alice", now);
        let blocked = |source| limiter.blocked(address(source), Some("alice"), now);
        assert!(blocked("2001:db8::3").is_some());
        assert!(blocked("2001:db8:0:1::3").is_none());
    }

    #[test]
    fn zero_disables_the_limit_and_old_failures_are_forgotten() {
        let (disabled, now) = (AttemptLimiter::new(0, BLOCK), Instant::now());
        fail(&disabled, 50, ip(1), "alice", now);
        assert_eq!(disabled.blocked(ip(1), Some("alice"), now), None);
        assert!(disabled.failures.is_empty());

        let limiter = AttemptLimiter::new(3, BLOCK);
        fail(&limiter, 3, ip(1), "alice", now);
        limiter.purge_at(now + BLOCK);
        assert!(limiter.failures.is_empty());
    }
}
