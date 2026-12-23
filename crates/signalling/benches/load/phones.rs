use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{interval, sleep, timeout};
use voip_testkit::{accounts, time_exchange, Phone, PhoneCall, Server};

use crate::meter::{spread, Audio};
use crate::PROGRAM;

/// Start a server for `count` subscribers.
pub async fn server_for(count: usize) -> Server {
    let accounts = accounts(count);
    // As in production, except for the subscribers.
    Server::start(PROGRAM, &[("SIP_ACCOUNTS", &accounts)]).await
}

/// People who call others, who always answer.
pub struct Callers {
    callers: Vec<Arc<Phone>>,
    callees: Vec<JoinHandle<()>>,
}

impl Callers {
    /// `user0` calls `user1`, `user2` calls `user3`, and so on.
    pub async fn new(server: &Server, count: usize) -> Self {
        let (mut callers, mut callees) = (Vec::new(), Vec::new());
        for number in 0..count {
            let caller = server.registered(&format!("user{}", 2 * number)).await;
            callers.push(Arc::new(caller));
            let callee = server.registered(&format!("user{}", 2 * number + 1)).await;
            callees.push(tokio::spawn(always_answer(callee)));
        }
        Self { callers, callees }
    }

    /// Each one calls, hangs up as soon as they are answered, and calls again
    /// at once.
    pub async fn call_for(&self, duration: Duration) -> Outcome {
        self.call_every(Duration::ZERO, duration).await
    }

    /// Same, with at least `period` between two calls of the same person.
    pub async fn call_every(&self, period: Duration, duration: Duration) -> Outcome {
        /// Nobody waits longer.
        const PATIENCE: Duration = Duration::from_secs(5);
        let end = Instant::now() + duration;
        let mut calling = JoinSet::new();
        for (number, caller) in self.callers.iter().enumerate() {
            let caller = Arc::clone(caller);
            let callee = format!("user{}", 2 * number + 1);
            calling.spawn(async move {
                let mut outcome = Outcome::default();
                while Instant::now() < end {
                    let dialed = Instant::now();
                    let call = caller.dial(&callee).await;
                    match timeout(PATIENCE, call.answered()).await {
                        Ok(Ok(())) => outcome.answered.push(dialed.elapsed()),
                        Ok(Err(status)) => outcome.failed.push(status),
                        Err(_) => outcome.failed.push(0),
                    }
                    let _ = timeout(PATIENCE, call.leg().hang_up()).await;
                    sleep(period.saturating_sub(dialed.elapsed())).await;
                }
                outcome
            });
        }
        let outcomes = calling.join_all().await;
        let mut all = Outcome::default();
        for outcome in outcomes {
            all.answered.extend(outcome.answered);
            all.failed.extend(outcome.failed);
        }
        all
    }
}

/// What happened to the calls.
#[derive(Default)]
pub struct Outcome {
    /// Time that each caller waited for the answer.
    pub answered: Vec<Duration>,
    /// Status of each refusal, zero for the calls that nobody answered.
    pub failed: Vec<u16>,
}

impl Outcome {
    pub fn assert_none_failed(&self) {
        assert!(self.failed.is_empty(), "calls failed: {:?}", self.failed);
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (count, failed) = (self.answered.len(), self.failed.len());
        let delays = spread(self.answered.clone());
        write!(
            f,
            "{count} calls answered in {delays}, {failed} not answered"
        )
    }
}

impl Drop for Callers {
    fn drop(&mut self) {
        for callee in &self.callees {
            callee.abort();
        }
    }
}

async fn always_answer(mut phone: Phone) {
    /// Well before the server forgets the phone.
    const RENEWAL: Duration = Duration::from_secs(100);
    let mut renewal = interval(RENEWAL);
    loop {
        tokio::select! {
            call = phone.next_call() => match call {
                Some(call) => {
                    call.try_to_accept().await;
                }
                None => return,
            },
            _ = renewal.tick() => assert_eq!(phone.register().await, 200),
        }
    }
}

/// Everyone speaks at once.
pub async fn everyone_speaks(talks: &[Arc<(PhoneCall, PhoneCall)>], duration: Duration) -> Audio {
    /// Whatever arrives later is useless.
    const PATIENCE: Duration = Duration::from_secs(1);
    let mut speaking = JoinSet::new();
    for (number, talk) in talks.iter().enumerate() {
        let talk = Arc::clone(talk);
        speaking.spawn(async move {
            // Real phones do not speak at the very same instant.
            sleep(Duration::from_micros(number as u64 * 137 % 20_000)).await;
            time_exchange(&talk.0, &talk.1, duration, PATIENCE).await
        });
    }
    Audio::of(speaking.join_all().await.concat())
}
