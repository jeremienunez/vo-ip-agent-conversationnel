use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use tracing::warn;

use voip_common::event_bus::subjects;
use voip_common::proto::common::{Event, EventType};
use voip_common::EventBus;
use voip_core::ports::{Notice, Observer};

use super::{to_event, Backlog};

/// Publishes what happens on NATS.
pub struct EventPublisher {
    service: String,
    backlog: Backlog<Event>,
}

impl EventPublisher {
    pub fn new(bus: EventBus, service: String) -> Self {
        let backlog = Backlog::new(|mut events: UnboundedReceiver<Event>| async move {
            while let Some(event) = events.recv().await {
                let subject = subject(event.r#type());
                if let Err(error) = bus.publish(subject, &event).await {
                    warn!(%error, subject, "event not published");
                }
            }
            if let Err(error) = bus.flush().await {
                warn!(%error, "last events may not have reached NATS");
            }
        });
        Self { service, backlog }
    }

    /// Wait until everything is published, at most `limit`.
    pub async fn finish(&self, limit: Duration) {
        self.backlog.finish(limit).await;
    }
}

impl Observer for EventPublisher {
    fn notify(&self, notice: &Notice) {
        self.backlog.push(to_event(notice, &self.service));
    }
}

fn subject(event: EventType) -> &'static str {
    match event {
        EventType::CallStarted => subjects::CALL_STARTED,
        EventType::CallAnswered => subjects::CALL_ANSWERED,
        EventType::CallHeld => subjects::CALL_HELD,
        EventType::CallResumed => subjects::CALL_RESUMED,
        EventType::CallTransferred => subjects::CALL_TRANSFERRED,
        EventType::CallEnded => subjects::CALL_ENDED,
        EventType::CallFailed => subjects::CALL_FAILED,
        EventType::RegistrationExpired => subjects::REGISTRATION_EXPIRED,
        _ => subjects::REGISTRATION_SUCCESS,
    }
}
