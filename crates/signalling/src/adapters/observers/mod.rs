//! Those who are told what happens to the calls and to the registrations.
//!
//! | File        | Told                                                     |
//! |-------------|----------------------------------------------------------|
//! | `metrics`   | Prometheus                                               |
//! | `journal`   | The call journal, in PostgreSQL                          |
//! | `event_bus` | The rest of the platform, over NATS                      |
//! | `broadcast` | The clients connected to the control interface           |
//! | `event`     | The events, as they are written for others               |
//! | `backlog`   | Queue in front of something slow                         |

mod backlog;
mod broadcast;
mod event;
mod event_bus;
mod journal;
mod metrics;

use std::sync::Arc;

use voip_core::ports::{Notice, Observer};

pub use backlog::Backlog;
pub use broadcast::Broadcast;
pub use event::{event_type, timestamp, to_event};
pub use event_bus::EventPublisher;
pub use journal::CallJournal;
pub use metrics::CallMetrics;

/// Tells everyone, in order.
pub struct Observers(pub Vec<Arc<dyn Observer>>);

impl Observer for Observers {
    fn notify(&self, notice: &Notice) {
        for observer in &self.0 {
            observer.notify(notice);
        }
    }
}
