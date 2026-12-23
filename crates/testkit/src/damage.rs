//! Damages valid messages, as a broken phone, a bad network or an attacker
//! would, and checks that nothing stops the code that reads them.
//!
//! The same seed always gives the same messages. Two environment variables
//! change the campaigns: `FUZZ_SECONDS`, their duration, and `FUZZ_SEED`.

use std::fmt::Debug;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// No message may take longer than this to read. Encryption is about ten times
/// slower without optimisation.
const TOO_LONG: Duration = Duration::from_millis(if cfg!(debug_assertions) { 1000 } else { 50 });
/// Bytes of a message shown when it breaks something.
const SHOWN: usize = 1500;
/// Longest message made by repeating a piece of it.
const LONGEST: usize = 60_000;

/// Pieces that often break the code that reads SIP, SDP and HTTP.
const WORDS: [&str; 44] = [
    "\r\n",
    "\n",
    "\r",
    "\r\n ",
    "\r\n\r\n",
    "\0",
    "\t",
    " ",
    ":",
    ";",
    ",",
    "=",
    "<",
    ">",
    "\"",
    "\\",
    "\\\"",
    "@",
    "%",
    "%0",
    "%00",
    "%0d%0a",
    "%ff",
    "[",
    "]",
    "[::1]",
    "[::",
    "sip:",
    "sips:",
    "tel:",
    "*",
    "é",
    "\u{202e}",
    "٣",
    "-1",
    "0",
    "65536",
    "4294967295",
    "4294967296",
    "18446744073709551616",
    "99999999999999999999999999",
    "a=",
    "m=audio 0 RTP/AVP",
    "NaN",
];

/// Makes damaged copies of valid messages.
pub struct Damage(StdRng);

impl Damage {
    pub fn with_seed(seed: u64) -> Self {
        Self(StdRng::seed_from_u64(seed))
    }

    /// Copy of one of the `valid` messages, with one to six defects.
    pub fn copy_of(&mut self, valid: &[Vec<u8>]) -> Vec<u8> {
        let mut data = valid[self.0.gen_range(0..valid.len())].clone();
        for _ in 0..self.0.gen_range(1..=6) {
            self.damage(&mut data, valid);
        }
        data
    }

    fn damage(&mut self, data: &mut Vec<u8>, valid: &[Vec<u8>]) {
        let piece = self.piece_of(data);
        let place = self.0.gen_range(0..=data.len());
        match self.0.gen_range(0..10) {
            0 => {
                if let Some(byte) = data.get_mut(place) {
                    *byte = self.0.gen();
                }
            }
            1 => drop(data.drain(piece)),
            2 => {
                let copy = data[piece].to_vec();
                insert(data, place, &copy);
            }
            3 | 4 => {
                let word = WORDS[self.0.gen_range(0..WORDS.len())];
                insert(data, place, word.as_bytes());
            }
            5 => {
                let word = WORDS[self.0.gen_range(0..WORDS.len())];
                data.splice(piece, word.bytes());
            }
            6 => data.truncate(place),
            // The end of another message.
            7 => {
                let other = &valid[self.0.gen_range(0..valid.len())];
                data.truncate(place);
                data.extend(&other[self.0.gen_range(0..=other.len())..]);
            }
            8 => self.damage_a_number(data),
            // The same piece, over and over.
            _ => {
                let copy = &data[piece];
                let room = LONGEST.saturating_sub(data.len());
                let most = room / copy.len().max(1);
                let times = self.0.gen_range(0..=most.min(20_000));
                let copies = copy.repeat(times);
                insert(data, place, &copies);
            }
        }
    }

    fn piece_of(&mut self, data: &[u8]) -> std::ops::Range<usize> {
        let start = self.0.gen_range(0..=data.len());
        let length = self.0.gen_range(0..=(data.len() - start).min(40));
        start..start + length
    }

    /// Lengths, ports, counters and delays are the most dangerous fields.
    fn damage_a_number(&mut self, data: &mut Vec<u8>) {
        let from = self.0.gen_range(0..=data.len());
        let digits = |byte: &u8| byte.is_ascii_digit();
        let Some(start) = data[from..].iter().position(digits).map(|at| from + at) else {
            return;
        };
        let length = data[start..].iter().take_while(|byte| digits(byte)).count();
        let number = match self.0.gen_range(0..4) {
            0 => self.0.gen_range(0..10_u64),
            1 => u64::from(self.0.gen::<u16>()),
            2 => u64::from(self.0.gen::<u32>()),
            _ => self.0.gen(),
        };
        data.splice(start..start + length, number.to_string().bytes());
    }
}

fn insert(data: &mut Vec<u8>, place: usize, piece: &[u8]) {
    data.splice(place..place, piece.iter().copied());
}

static PANICS: AtomicUsize = AtomicUsize::new(0);

/// Count the panics of the whole program from now on. One that happens in a
/// task of a service does not stop the test, but in production it would stop
/// the service.
pub fn count_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let show = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            PANICS.fetch_add(1, Ordering::SeqCst);
            show(panic);
        }));
    });
}

pub fn assert_no_panic() {
    assert_eq!(PANICS.load(Ordering::SeqCst), 0, "a task panicked");
}

/// Duration of a campaign: one second, unless `FUZZ_SECONDS` says otherwise.
pub fn campaign_duration() -> Duration {
    Duration::from_secs(setting("FUZZ_SECONDS").unwrap_or(1))
}

pub fn campaign_seed() -> u64 {
    setting("FUZZ_SEED").unwrap_or(1)
}

fn setting<T: FromStr<Err: Debug>>(name: &str) -> Option<T> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .parse()
            .unwrap_or_else(|error| panic!("{name}: {error:?}")),
    )
}

/// Give damaged copies of the `valid` messages to `read`, which must neither
/// panic nor take long. Returns how many were read.
pub fn read_damaged(valid: &[Vec<u8>], read: impl Fn(&[u8])) -> u64 {
    let (seed, end) = (campaign_seed(), Instant::now() + campaign_duration());
    let mut damage = Damage::with_seed(seed);
    let mut count = 0;
    // The valid ones first: a mistake in the test must not go unnoticed.
    let mut next: Vec<Vec<u8>> = valid.to_vec();
    while Instant::now() < end {
        let data = next.pop().unwrap_or_else(|| damage.copy_of(valid));
        count += 1;
        let shown = || String::from_utf8_lossy(&data[..data.len().min(SHOWN)]).into_owned();
        let time = || {
            let started = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| read(&data)));
            assert!(
                result.is_ok(),
                "message {count} of seed {seed} causes a panic:\n{:?}",
                shown()
            );
            started.elapsed()
        };
        // The machine may have been busy with something else.
        let slow = time() > TOO_LONG && time().min(time()) > TOO_LONG;
        assert!(
            !slow,
            "message {count} of seed {seed} ({} bytes) takes too long to read:\n{:?}",
            data.len(),
            shown()
        );
    }
    count
}
