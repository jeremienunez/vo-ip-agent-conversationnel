use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinSet;

use crate::meter::{spread, Meter};
use crate::phones::server_for;

const PHONES: usize = 2000;
/// Time after which the last phone must be reachable again.
const PATIENCE: Duration = Duration::from_secs(10);

/// Every phone comes back at once, as after a power cut, then they all renew
/// their registration again and again.
pub async fn measure(duration: Duration) {
    println!("\n=== Registrations ===");
    let server = server_for(PHONES).await;
    let mut phones = Vec::new();
    for number in 0..PHONES {
        phones.push(Arc::new(server.phone(&format!("user{number}")).await));
    }

    let (meter, began) = (Meter::start(&server), Instant::now());
    let mut coming_back = JoinSet::new();
    for phone in &phones {
        let phone = Arc::clone(phone);
        coming_back.spawn(async move {
            assert_eq!(phone.register().await, 200);
            began.elapsed()
        });
    }
    let delays = coming_back.join_all().await;
    let (last, usage) = (began.elapsed(), meter.read(&server));
    println!("{PHONES} phones at once: {}; {usage}", spread(delays));
    assert!(last < PATIENCE, "{last:?} for everyone to come back");

    let (meter, end) = (Meter::start(&server), Instant::now() + duration);
    let mut renewing = JoinSet::new();
    for phone in phones.iter().take(64) {
        let phone = Arc::clone(phone);
        renewing.spawn(async move {
            let mut count = 0;
            while Instant::now() < end {
                assert_eq!(phone.register().await, 200);
                count += 1;
            }
            count
        });
    }
    let count: usize = renewing.join_all().await.into_iter().sum();
    let rate = count as f64 / duration.as_secs_f64();
    println!("afterwards: {rate:.0} per second; {}", meter.read(&server));
}
