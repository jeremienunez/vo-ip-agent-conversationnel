use std::time::Duration;

use crate::meter::Meter;
use crate::phones::{server_for, Callers};

/// People who call at the same time, step by step.
const STEPS: [usize; 4] = [1, 8, 32, 128];

/// Start and end calls as fast as possible.
pub async fn measure(step: Duration) {
    println!("\n=== Calls started and ended ===");
    for count in STEPS {
        let server = server_for(2 * count).await;
        let callers = Callers::new(&server, count).await;
        let meter = Meter::start(&server);
        let outcome = callers.call_for(step).await;
        let usage = meter.read(&server);
        let rate = outcome.answered.len() as f64 / step.as_secs_f64();
        println!("{count:>4} callers, {rate:.0} calls per second: {outcome}; {usage}");
        assert_eq!(outcome.failed, 0, "some calls failed");
    }
}
