use std::time::Duration;

/// Pace of the retransmissions (RFC 3261 §17.1.1.1).
#[derive(Debug, Clone, Copy)]
pub struct Timers {
    /// Usual round trip. The first retransmission leaves after this delay.
    pub t1: Duration,
    /// Longest delay between two retransmissions.
    pub t2: Duration,
    /// How long a message can remain in the network.
    pub t4: Duration,
}

impl Timers {
    /// How long an INVITE may stay without any answer: 200 ms by default.
    pub fn patience(&self) -> Duration {
        self.t1 * 2 / 5
    }

    /// Time after which nobody will answer any more.
    pub fn give_up(&self) -> Duration {
        self.t1 * 64
    }
}

impl Default for Timers {
    fn default() -> Self {
        Self {
            t1: Duration::from_millis(500),
            t2: Duration::from_secs(4),
            t4: Duration::from_secs(5),
        }
    }
}
