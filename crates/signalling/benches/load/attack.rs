use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinSet;
use tokio::time::interval;
use voip_testkit::conversation;
use voip_testkit::raw::RawPhone;

use crate::meter::Meter;
use crate::phones::{everyone_speaks, server_for, Callers};

/// Hostile requests per second, step by step.
const RATES: [usize; 6] = [0, 1_600, 8_000, 16_000, 40_000, 160_000];
const STRANGERS: usize = 16;
/// They do not share the address of the subscribers.
const ELSEWHERE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const TALKS: usize = 50;
const CALLERS: usize = 8;

/// Strangers send requests as fast as they can, while subscribers talk and
/// call.
pub async fn measure(duration: Duration) {
    println!("\n=== Attack ===");
    let server = server_for(2 * CALLERS).await;
    let alice = server.registered("alice").await;
    let mut bob = server.registered("bob").await;
    let mut talks = Vec::new();
    for _ in 0..TALKS {
        talks.push(Arc::new(conversation(&alice, &mut bob).await));
    }
    let callers = Callers::new(&server, CALLERS).await;
    for rate in RATES {
        let sent = Arc::new(AtomicU64::new(0));
        let mut strangers = JoinSet::new();
        for number in 0..STRANGERS {
            strangers.spawn(insist(server.sip_addr, number, rate, Arc::clone(&sent)));
        }
        let (meter, began) = (Meter::start(&server), Instant::now());
        let (audio, calls) = tokio::join!(
            everyone_speaks(&talks, duration),
            callers.call_for(duration)
        );
        let usage = meter.read(&server);
        let rate = sent.load(Ordering::Relaxed) as f64 / began.elapsed().as_secs_f64();
        strangers.shutdown().await;
        println!("{rate:.0} hostile requests per second: {audio}; {calls}; {usage}");
        assert!(audio.lost < 1.0, "the {TALKS} conversations suffer");
        assert!(!calls.answered.is_empty(), "nobody can call any more");
    }
}

/// Call and register without a password, `rate` times per second for all the
/// strangers together, and without listening.
async fn insist(server: SocketAddr, number: usize, rate: usize, sent: Arc<AtomicU64>) {
    const TICKS: usize = 100;
    let stranger = RawPhone::at(ELSEWHERE.into(), server, &format!("stranger{number}")).await;
    let mut ticker = interval(Duration::from_secs(1) / TICKS as u32);
    loop {
        ticker.tick().await;
        for request in 0..rate / STRANGERS / TICKS {
            let (method, callee) =
                [("REGISTER", ""), ("INVITE", "alice"), ("OPTIONS", "")][request % 3];
            stranger.send(stranger.request(method, callee, None)).await;
            sent.fetch_add(1, Ordering::Relaxed);
        }
    }
}
