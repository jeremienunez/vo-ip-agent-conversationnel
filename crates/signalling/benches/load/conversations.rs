use std::sync::Arc;
use std::time::{Duration, Instant};

use voip_testkit::conversation;

use crate::meter::Meter;
use crate::phones::{everyone_speaks, server_for};

/// Conversations at once, step by step.
const STEPS: [usize; 9] = [50, 100, 250, 500, 750, 1000, 1500, 2000, 3000];
/// What a modest machine must carry at least.
const EXPECTED: usize = 100;

/// Add conversations until the audio suffers.
pub async fn measure(step: Duration) {
    println!("\n=== Conversations at once ===");
    let server = server_for(0).await;
    let alice = server.registered("alice").await;
    let mut bob = server.registered("bob").await;
    let mut talks = Vec::new();
    let mut carried = 0;
    for count in STEPS {
        let (missing, began) = (count - talks.len(), Instant::now());
        for _ in 0..missing {
            talks.push(Arc::new(conversation(&alice, &mut bob).await));
        }
        let setup = began.elapsed().as_secs_f64() * 1000.0 / missing as f64;

        let meter = Meter::start(&server);
        let audio = everyone_speaks(&talks, step).await;
        let usage = meter.read(&server);
        println!("{count:>5}: {audio}, {setup:.1} ms to start one more; {usage}");
        if !audio.is_good() {
            break;
        }
        carried = count;
    }
    println!("carried without anyone noticing: {carried} conversations");
    assert!(carried >= EXPECTED, "less than {EXPECTED} conversations");
}
