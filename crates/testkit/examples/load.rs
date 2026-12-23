//! How many conversations can one server carry on this machine?
//!
//! ```sh
//! cargo run --release -p voip-testkit --example load -- 200 15
//! ```
//!
//! Starts a server, puts the given number of pairs of phones in conversation
//! for the given number of seconds, then tells what was lost on the way. The
//! phones run in the same program: the server alone needs less than what is
//! shown.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use tokio::task::JoinSet;
use voip_testkit::{exchange_tones, PhoneCall, Platform};

#[tokio::main]
async fn main() {
    let mut arguments = std::env::args().skip(1).map(|value| {
        let number = value.parse::<u32>();
        number.expect("usage: load [conversations] [seconds]")
    });
    let conversations = arguments.next().unwrap_or(100);
    let duration = Duration::from_secs(arguments.next().unwrap_or(10).into());

    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let started = Instant::now();
    let mut calls = Vec::new();
    for _ in 0..conversations {
        calls.push(platform.conversation(&alice, &mut bob).await);
    }
    let setup = started.elapsed() / conversations.max(1);
    println!("{conversations} conversations, {setup:.1?} to establish each");

    let processor = processor_time();
    let mut talks = JoinSet::new();
    for (alice_call, bob_call) in calls {
        talks.spawn(talk(alice_call, bob_call, duration));
    }
    let heard: usize = talks.join_all().await.into_iter().sum();
    // Fifty packets of 160 samples per second, in each direction.
    let sent = 2 * u64::from(conversations) * duration.as_secs() * 50 * 160;
    let lost = 100.0 * (1.0 - heard as f64 / sent as f64);
    println!("audio lost: {lost:.3} %");
    if let (Some(before), Some(after)) = (processor, processor_time()) {
        let cores = (after - before) / duration.as_secs_f64();
        println!("processor: {cores:.2} cores, phones included");
    }
    if let Some(megabytes) = memory_peak() {
        println!("memory: {megabytes:.0} MB at most, phones included");
    }
    platform.service.shut_down().await;
}

/// Samples heard by both parties.
async fn talk(alice: PhoneCall, bob: PhoneCall, duration: Duration) -> usize {
    let (by_alice, by_bob) = exchange_tones((&alice, 400.0), (&bob, 1000.0), duration).await;
    by_alice.len() + by_bob.len()
}

/// Seconds of processor used by this program so far, on Linux.
fn processor_time() -> Option<f64> {
    const TICKS_PER_SECOND: f64 = 100.0;
    let status = std::fs::read_to_string("/proc/self/stat").ok()?;
    let fields: Vec<&str> = status.rsplit_once(')')?.1.split_whitespace().collect();
    let user: f64 = fields.get(11)?.parse().ok()?;
    let system: f64 = fields.get(12)?.parse().ok()?;
    Some((user + system) / TICKS_PER_SECOND)
}

/// Most memory this program ever had, on Linux.
fn memory_peak() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let peak = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?;
    let kilobytes: f64 = peak.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kilobytes / 1000.0)
}
