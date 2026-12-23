use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::{self, MissedTickBehavior};

use voip_common::{Metrics, Result};
use voip_core::usecases::{AttemptLimiter, PhoneBook};

use crate::adapters::sip::IdentityCheck;

const INTERVAL: Duration = Duration::from_secs(5);

/// Forgets what is out of date.
pub struct Housekeeping {
    phones: Arc<PhoneBook>,
    attempts: Arc<AttemptLimiter>,
    identity: Arc<IdentityCheck>,
    registrations: prometheus::Gauge,
}

impl Housekeeping {
    pub fn new(
        phones: Arc<PhoneBook>,
        attempts: Arc<AttemptLimiter>,
        identity: Arc<IdentityCheck>,
        metrics: &Metrics,
    ) -> Result<Self> {
        Ok(Self {
            phones,
            attempts,
            identity,
            registrations: metrics
                .register_gauge("voip_registrations_active", "Phones currently registered")?,
        })
    }

    /// Work until `stop` resolves.
    pub async fn run(self, stop: impl Future<Output = ()>) {
        let mut ticker = time::interval(INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tokio::pin!(stop);
        loop {
            tokio::select! {
                _ = ticker.tick() => self.clean(),
                () = &mut stop => return,
            }
        }
    }

    fn clean(&self) {
        self.phones.purge_expired();
        self.registrations.set(self.phones.all().len() as f64);
        self.attempts.purge();
        self.identity.purge();
    }
}
