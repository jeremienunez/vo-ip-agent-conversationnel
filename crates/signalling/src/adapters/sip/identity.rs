use std::sync::Arc;
use std::time::Duration;

use tracing::error;

use voip_common::storage::validate_sip_username;
use voip_core::ports::AccountStore;
use voip_core::usecases::AttemptLimiter;
use voip_sip::auth::{Credentials, DigestServer, Verdict};
use voip_sip::message::headers;
use voip_sip::{Peer, Request};

/// Finds out who sent a request, with its Digest proof.
pub struct IdentityCheck {
    digest: DigestServer,
    accounts: Arc<dyn AccountStore>,
    attempts: Arc<AttemptLimiter>,
}

/// Who sent a request.
pub enum Identity {
    Known(String),
    /// Nobody knows yet: the phone must answer this challenge.
    Unproven {
        challenge: String,
    },
    /// Too many wrong passwords.
    Blocked {
        retry_after: Duration,
    },
    /// The accounts cannot be read.
    Unavailable,
}

impl IdentityCheck {
    pub fn new(
        domain: &str,
        accounts: Arc<dyn AccountStore>,
        attempts: Arc<AttemptLimiter>,
    ) -> Self {
        Self {
            digest: DigestServer::new(domain),
            accounts,
            attempts,
        }
    }

    pub async fn check(&self, request: &Request, peer: Peer) -> Identity {
        let source = peer.address.ip();
        let challenge = |stale| Identity::Unproven {
            challenge: self.digest.challenge(source, stale),
        };
        // What cannot be the proof of anyone is not an attempt either: it may
        // come from someone else, who forges this address.
        let credentials = request
            .headers
            .get(headers::AUTHORIZATION)
            .and_then(Credentials::parse)
            .filter(|credentials| validate_sip_username(&credentials.username).is_ok());
        let Some(credentials) = credentials else {
            return challenge(false);
        };
        let user = credentials.username.as_str();
        let blocked = || self.attempts.blocked(source, Some(user));
        if let Some(retry_after) = blocked() {
            return Identity::Blocked { retry_after };
        }
        let secret = match self.accounts.digest_secret(user).await {
            Ok(secret) => secret,
            Err(error) => {
                error!(%error, "credential lookup failed");
                return Identity::Unavailable;
            }
        };
        let verdict = self
            .digest
            .verify(&credentials, request, source, secret.as_deref());
        // Other attempts may have failed since the first look.
        let retry_after = match verdict {
            // The password was not looked at: this is not an attempt.
            Verdict::Stale => return challenge(true),
            Verdict::Accepted => blocked(),
            Verdict::Wrong => self.attempts.failed(source, user),
        };
        match (retry_after, verdict) {
            (Some(retry_after), _) => Identity::Blocked { retry_after },
            (None, Verdict::Accepted) => {
                self.attempts.succeeded(source, user);
                Identity::Known(user.to_string())
            }
            (None, _) => challenge(false),
        }
    }

    /// Forget the proofs that cannot be used again.
    pub fn purge(&self) {
        self.digest.purge();
    }
}

/// Value of `Retry-After`.
pub fn seconds(delay: Duration) -> u64 {
    delay.as_secs().max(1)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use tokio::task::JoinSet;

    use voip_common::digest::ha1;
    use voip_core::ports::AccountStoreError;
    use voip_sip::auth::{answer_challenge, Login};
    use voip_sip::{Method, Protocol, SipUri};

    use super::*;

    const DOMAIN: &str = "pbx.test";
    const SOURCE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));

    /// Knows Alice, but takes time to remember her, as a database does.
    struct SlowAccounts;

    #[async_trait::async_trait]
    impl AccountStore for SlowAccounts {
        async fn digest_secret(&self, user: &str) -> Result<Option<String>, AccountStoreError> {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok((user == "alice").then(|| ha1("alice", DOMAIN, "right")))
        }
    }

    fn identity_check(max_failures: u32) -> Arc<IdentityCheck> {
        let attempts = AttemptLimiter::new(max_failures, Duration::from_secs(60));
        let accounts = Arc::new(SlowAccounts);
        Arc::new(IdentityCheck::new(DOMAIN, accounts, Arc::new(attempts)))
    }

    /// REGISTER of Alice with this password.
    async fn attempt(check: &IdentityCheck, password: &str) -> Identity {
        let peer = Peer {
            protocol: Protocol::Udp,
            address: (SOURCE, 5060).into(),
        };
        let mut request = Request::new(Method::Register, SipUri::new(None, DOMAIN, None));
        let Identity::Unproven { challenge } = check.check(&request, peer).await else {
            panic!("a challenge was expected");
        };
        let login = Login {
            username: "alice".into(),
            password: password.into(),
        };
        let proof = answer_challenge(&challenge, &login, &request.method, &request.uri);
        request.headers.push(headers::AUTHORIZATION, proof.unwrap());
        check.check(&request, peer).await
    }

    /// Guesses sent all at once are all looked up before the first is judged.
    #[tokio::test]
    async fn guessing_in_parallel_gives_no_more_attempts() {
        let check = identity_check(3);
        let mut guesses = JoinSet::new();
        for guess in 0..100 {
            let check = Arc::clone(&check);
            // The right password comes late in the list.
            let password = if guess == 90 { "right" } else { "wrong" };
            guesses.spawn(async move { attempt(&check, password).await });
        }
        let verdicts = guesses.join_all().await;
        let count = |matches: fn(&Identity) -> bool| {
            verdicts.iter().filter(|verdict| matches(verdict)).count()
        };
        let refused = count(|verdict| matches!(verdict, Identity::Unproven { .. }));
        assert_eq!(refused, 3, "passwords were tried beyond the limit");
        assert_eq!(count(|verdict| matches!(verdict, Identity::Known(_))), 0);
    }
}
