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
        let challenge = |stale| Identity::Unproven {
            challenge: self.digest.challenge(stale),
        };
        let Some(proof) = request.headers.get(headers::AUTHORIZATION) else {
            return challenge(false);
        };
        let source = peer.address.ip();
        let credentials = Credentials::parse(proof);
        // A name that no account can have is not worth remembering.
        let user = credentials
            .as_ref()
            .map(|credentials| credentials.username.as_str())
            .filter(|user| validate_sip_username(user).is_ok());

        if let Some(retry_after) = self.attempts.blocked(source, user) {
            return Identity::Blocked { retry_after };
        }
        let (Some(credentials), Some(user)) = (&credentials, user) else {
            self.attempts.failed(source, user);
            return challenge(false);
        };
        let secret = match self.accounts.digest_secret(user).await {
            Ok(secret) => secret,
            Err(error) => {
                error!(%error, "credential lookup failed");
                return Identity::Unavailable;
            }
        };
        let verdict = self.digest.verify(
            credentials,
            &request.method,
            &request.uri,
            secret.as_deref(),
        );
        match verdict {
            Verdict::Accepted => {
                self.attempts.succeeded(source, user);
                Identity::Known(user.to_string())
            }
            // The password was not looked at: this is not an attempt.
            Verdict::Stale => challenge(true),
            Verdict::Wrong => {
                self.attempts.failed(source, Some(user));
                challenge(false)
            }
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
