use std::fmt;
use std::time::{Duration, Instant};

use voip_testkit::{Server, Usage};

/// What the server and the phones consume from now on.
pub struct Meter {
    began: Instant,
    server: Option<Usage>,
    phones: Option<Usage>,
}

impl Meter {
    pub fn start(server: &Server) -> Self {
        Self {
            began: Instant::now(),
            server: server.program.usage(),
            phones: phones(),
        }
    }

    /// Cores used on average, and memory: "1.25 cores, 40 MB".
    pub fn read(&self, server: &Server) -> String {
        let seconds = self.began.elapsed().as_secs_f64();
        let cores = |before: Option<Usage>, after: Option<Usage>| {
            Some((after?.processor - before?.processor) / seconds)
        };
        let after = server.program.usage();
        let (Some(server), Some(phones)) =
            (cores(self.server, after), cores(self.phones, phones()))
        else {
            return "consumption unknown on this system".into();
        };
        let memory = after.map_or(0.0, |usage| usage.memory);
        format!("server: {server:.2} cores, {memory:.0} MB (phones: {phones:.2} cores)")
    }
}

/// This very program.
fn phones() -> Option<Usage> {
    Usage::of(std::process::id())
}

/// How the audio went through the server.
pub struct Audio {
    /// Share of the packets that did not arrive, in percent.
    pub lost: f64,
    /// 99 % of the packets took less than that.
    pub delay: Duration,
}

impl Audio {
    pub fn of(packets: Vec<Option<Duration>>) -> Self {
        let sent = packets.len();
        let mut delays: Vec<Duration> = packets.into_iter().flatten().collect();
        delays.sort_unstable();
        Self {
            lost: 100.0 * (1.0 - delays.len() as f64 / sent as f64),
            delay: share_of(&delays, 0.99),
        }
    }

    /// Whether nobody notices anything: phones make up for the packets that
    /// are a little late, up to three of them.
    pub fn is_good(&self) -> bool {
        self.lost <= 0.1 && self.delay <= Duration::from_millis(60)
    }
}

impl fmt::Display for Audio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let delay = milliseconds(self.delay);
        write!(
            f,
            "{:.3} % of the audio lost, 99 % in less than {delay:.1} ms",
            self.lost
        )
    }
}

pub fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Longest of the `share` shortest delays, once sorted.
fn share_of(delays: &[Duration], share: f64) -> Duration {
    let index = (delays.len() as f64 * share) as usize;
    let delay = delays.get(index).or(delays.last());
    delay.copied().unwrap_or_default()
}

/// "median 2 ms, 99 % under 7 ms, longest 12 ms"
pub fn spread(mut delays: Vec<Duration>) -> String {
    delays.sort_unstable();
    let at = |share| milliseconds(share_of(&delays, share));
    format!(
        "median {:.1} ms, 99 % under {:.1} ms, longest {:.1} ms",
        at(0.5),
        at(0.99),
        at(1.0)
    )
}
