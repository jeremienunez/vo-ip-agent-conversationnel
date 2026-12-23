//! Plays the scenarios of the `features` folder, at the root of the
//! repository, on a real service and with real calls between softphones.
//!
//! | File                      | Role                                        |
//! |---------------------------|---------------------------------------------|
//! | `features/<name>.feature` | What the service must do, in plain English  |
//! | `steps/<name>.rs`         | What each sentence of that file does        |
//! | `switchboard`             | What a scenario remembers between sentences |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Of the macros that collect the steps.
#![allow(unexpected_cfgs)]

mod steps;
mod switchboard;

use cucumber::writer::Stats;
use cucumber::World;

use switchboard::Switchboard;

const FEATURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../features");
/// Scenarios played at the same time, each on its own service.
const SCENARIOS: usize = 8;

#[tokio::test(flavor = "multi_thread")]
async fn the_service_behaves_as_described() {
    let report = Switchboard::cucumber()
        .max_concurrent_scenarios(SCENARIOS)
        // A sentence that no step understands is a failure.
        .fail_on_skipped()
        .with_default_cli()
        .run(FEATURES)
        .await;
    assert!(report.passed_steps() > 0, "no scenario found in {FEATURES}");
    assert!(!report.execution_has_failed(), "see the scenarios above");
}
