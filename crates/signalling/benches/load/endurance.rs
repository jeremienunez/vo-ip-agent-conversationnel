use std::time::{Duration, Instant};

use tokio::time::sleep;

use crate::phones::{server_for, Callers};

const CALLERS: usize = 16;
/// Between two calls of the same person: a hundred calls per second in all. The
/// rate must not change, since the memory depends on it.
const PERIOD: Duration = Duration::from_millis(160);
const STEPS: u32 = 12;
/// The proof of identity of each call is remembered for five minutes, so that
/// nobody can use it again: the memory grows until then.
const SETTLING: Duration = Duration::from_secs(330);
/// Growth after that, in percent: the memory given back by some calls is not
/// always the one that others ask for.
const TOLERATED: f64 = 10.0;

/// Time left to the last calls to end.
const LAST_WORDS: Duration = Duration::from_secs(20);

/// Calls follow one another. Nothing of them must stay.
pub async fn measure(duration: Duration) {
    println!("\n=== Endurance ===");
    let mut server = server_for(2 * CALLERS).await;
    let callers = Callers::new(&server, CALLERS).await;
    let files = server.metric("voip_process_open_fds").await;
    let step = duration / STEPS;
    let (mut total, mut settled) = (0, None);
    let mut last = 0.0;
    for number in 1..=STEPS {
        let outcome = callers.call_every(PERIOD, step).await;
        outcome.assert_none_failed();
        total += outcome.answered.len();
        let Some(usage) = server.program.usage() else {
            println!("memory unknown on this system");
            continue;
        };
        last = usage.memory;
        println!(
            "{:>4} s: {total} calls, {last:.1} MB",
            (step * number).as_secs()
        );
        if step * number >= SETTLING && settled.is_none() {
            settled = Some(last);
        }
    }

    // The server still has to tell the callees that the last calls are over. A
    // forgotten call would stay longer: the silence is only cut after a minute.
    let deadline = Instant::now() + LAST_WORDS;
    for name in ["voip_calls_active_total", "voip_media_sessions_active"] {
        while server.metric(name).await > 0.0 {
            assert!(Instant::now() < deadline, "{name}: some calls never end");
            sleep(Duration::from_millis(100)).await;
        }
    }
    let left = server.metric("voip_process_open_fds").await - files;
    println!("open files left behind: {left}");
    assert!(left < 5.0, "sockets are not closed");
    if let Some(settled) = settled {
        let growth = 100.0 * (last / settled - 1.0);
        println!("memory: {growth:+.1} % once settled");
        assert!(growth < TOLERATED, "the memory never stops growing");
    } else {
        println!("too short to tell whether the memory stops growing");
    }
    assert!(server.program.stop().await.success());
}
