//! Live calls: their state, what is announced about them, and the journal.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use dashmap::DashMap;
use parking_lot::Mutex;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use uuid::Uuid;

use voip_common::events::subjects;
use voip_common::proto::common::{Event, EventType};
use voip_common::storage::CallRecord;
use voip_common::{EventBus, Metrics, Storage, TraceContext};
use voip_media::SessionQuality;

use crate::location::Binding;
use crate::uri::SipAddress;

/// Events kept for a slow gRPC subscriber before it starts losing some.
const SUBSCRIBER_BACKLOG: usize = 1024;
const JOURNAL_ATTEMPTS: u32 = 5;

/// Progress of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Initiating,
    Ringing,
    Answered,
    Held,
    Terminated,
    Failed,
}

/// Who started the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallDirection {
    /// A phone called.
    Inbound,
    /// The call was requested through the API.
    Outbound,
}

/// Snapshot of a call.
#[derive(Debug, Clone)]
pub struct CallInfo {
    pub id: Uuid,
    pub sip_call_id: String,
    pub caller: SipAddress,
    pub callee: SipAddress,
    pub direction: CallDirection,
    pub state: CallState,
    pub codec: Option<String>,
    pub started_at: DateTime<Utc>,
    pub answered_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub sip_status: Option<u16>,
    pub end_reason: Option<String>,
    pub quality: Option<SessionQuality>,
}

/// How a call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEnd {
    /// SIP status sent to the caller. `None` once the call was answered.
    pub status: Option<u16>,
    pub reason: String,
}

impl CallEnd {
    pub fn hangup(reason: impl Into<String>) -> Self {
        Self {
            status: None,
            reason: reason.into(),
        }
    }

    pub fn failure(status: u16, reason: impl Into<String>) -> Self {
        Self {
            status: Some(status),
            reason: reason.into(),
        }
    }
}

/// Something happened to a call or to a registration.
#[derive(Debug, Clone)]
pub enum Notice {
    Call(EventType, CallInfo),
    Registration(EventType, Binding),
}

impl Notice {
    pub fn event_type(&self) -> EventType {
        match self {
            Self::Call(event_type, _) | Self::Registration(event_type, _) => *event_type,
        }
    }

    fn subject(&self) -> &'static str {
        match self.event_type() {
            EventType::CallStarted => subjects::CALL_STARTED,
            EventType::CallAnswered => subjects::CALL_ANSWERED,
            EventType::CallHeld => subjects::CALL_HELD,
            EventType::CallResumed => subjects::CALL_RESUMED,
            EventType::CallEnded => subjects::CALL_ENDED,
            EventType::CallFailed => subjects::CALL_FAILED,
            EventType::RegistrationExpired => subjects::REGISTRATION_EXPIRED,
            _ => subjects::REGISTRATION_SUCCESS,
        }
    }

    /// The event published on NATS.
    pub fn to_event(&self, service: &str) -> Event {
        let (correlation_id, metadata) = match self {
            Self::Call(_, call) => {
                let mut metadata = vec![
                    ("call_id", call.id.to_string()),
                    ("sip_call_id", call.sip_call_id.clone()),
                    ("caller", call.caller.to_string()),
                    ("callee", call.callee.to_string()),
                ];
                if let Some(status) = call.sip_status {
                    metadata.push(("sip_status", status.to_string()));
                }
                if let Some(reason) = &call.end_reason {
                    metadata.push(("reason", reason.clone()));
                }
                if let (Some(answered), Some(ended)) = (call.answered_at, call.ended_at) {
                    let duration = (ended - answered).num_milliseconds();
                    metadata.push(("duration_ms", duration.to_string()));
                }
                (call.id, metadata)
            }
            Self::Registration(_, binding) => (
                binding.id,
                vec![
                    ("registration_id", binding.id.to_string()),
                    ("user", binding.user.clone()),
                    ("source_ip", binding.source.ip().to_string()),
                    ("expires_at", binding.expires_at.to_rfc3339()),
                ],
            ),
        };
        let mut metadata: std::collections::HashMap<String, String> = metadata
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        metadata.insert(
            "trace_id".into(),
            TraceContext::current().trace_id().to_string(),
        );
        Event {
            id: Uuid::now_v7().to_string(),
            r#type: self.event_type().into(),
            timestamp: Some(timestamp(Utc::now())),
            service: service.to_string(),
            correlation_id: correlation_id.to_string(),
            metadata,
            payload: Vec::new(),
        }
    }
}

/// Protobuf form of a date.
pub fn timestamp(date: DateTime<Utc>) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: date.timestamp(),
        nanos: date.timestamp_subsec_nanos() as i32,
    }
}

struct CallMetrics {
    active: prometheus::Gauge,
    total: prometheus::CounterVec,
    setup: prometheus::Histogram,
    duration: prometheus::Histogram,
    journal_errors: prometheus::Counter,
}

/// Registry of the live calls. Every change goes through it, so that metrics,
/// events and journal always tell the same story.
pub struct Calls {
    live: DashMap<Uuid, CallInfo>,
    node: String,
    notices: broadcast::Sender<Notice>,
    bus_tx: Mutex<Option<mpsc::UnboundedSender<Notice>>>,
    journal_tx: Mutex<Option<mpsc::UnboundedSender<CallRecord>>>,
    metrics: CallMetrics,
}

/// Background writers started by [`Calls::new`]. They finish once
/// [`Calls::close`] was called and everything it queued is written.
pub struct Writers(Vec<JoinHandle<()>>);

impl Writers {
    /// Wait for the queues to drain, at most `timeout`.
    pub async fn finish(self, timeout: Duration) {
        for mut task in self.0 {
            if tokio::time::timeout(timeout, &mut task).await.is_err() {
                warn!("events or call records were lost: the backend is too slow");
                task.abort();
            }
        }
    }
}

impl Calls {
    /// `node` identifies this instance in the journal.
    pub fn new(
        node: String,
        service: String,
        metrics: &Metrics,
        events: Option<EventBus>,
        storage: Option<Storage>,
    ) -> (Arc<Self>, Writers) {
        let metrics = CallMetrics {
            active: metrics.register_gauge("voip_calls_active_total", "Calls in progress"),
            total: metrics.register_counter_vec(
                "voip_calls_total",
                "Finished calls by outcome",
                &["outcome"],
            ),
            setup: metrics.register_histogram_with_buckets(
                "voip_call_setup_duration_seconds",
                "Time between the call request and the answer, ringing included",
                &[0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 20.0, 30.0, 60.0],
            ),
            duration: metrics.register_histogram_with_buckets(
                "voip_call_duration_seconds",
                "Conversation time of the answered calls",
                &[1.0, 10.0, 30.0, 60.0, 180.0, 600.0, 1800.0, 3600.0],
            ),
            journal_errors: metrics.register_counter(
                "voip_call_journal_errors_total",
                "Call records that could not be written to the database",
            ),
        };
        let mut writers = Vec::new();
        let bus_tx = events.map(|bus| {
            let (tx, rx) = mpsc::unbounded_channel();
            writers.push(tokio::spawn(publish_events(bus, service, rx)));
            tx
        });
        let journal_tx = storage.map(|storage| {
            let (tx, rx) = mpsc::unbounded_channel();
            let errors = metrics.journal_errors.clone();
            writers.push(tokio::spawn(write_journal(storage, errors, rx)));
            tx
        });
        let calls = Self {
            live: DashMap::new(),
            node,
            notices: broadcast::channel(SUBSCRIBER_BACKLOG).0,
            bus_tx: Mutex::new(bus_tx),
            journal_tx: Mutex::new(journal_tx),
            metrics,
        };
        (Arc::new(calls), Writers(writers))
    }

    /// Stop feeding NATS and the journal, so that the writers can finish.
    pub fn close(&self) {
        self.bus_tx.lock().take();
        self.journal_tx.lock().take();
    }

    /// Follow what happens to calls and registrations from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    /// Announce something to the subscribers and to NATS.
    pub fn announce(&self, notice: Notice) {
        if let Some(bus) = self.bus_tx.lock().as_ref() {
            let _ = bus.send(notice.clone());
        }
        // Fails when nobody listens, which is fine.
        let _ = self.notices.send(notice);
    }

    /// Record a new call.
    pub fn start(
        &self,
        id: Uuid,
        sip_call_id: String,
        caller: SipAddress,
        callee: SipAddress,
        direction: CallDirection,
    ) {
        let call = CallInfo {
            id,
            sip_call_id,
            caller,
            callee,
            direction,
            state: CallState::Initiating,
            codec: None,
            started_at: Utc::now(),
            answered_at: None,
            ended_at: None,
            sip_status: None,
            end_reason: None,
            quality: None,
        };
        info!(call_id = %id, caller = %call.caller, callee = %call.callee, "call started");
        self.live.insert(id, call.clone());
        self.metrics.active.set(self.live.len() as f64);
        self.record(&call);
        self.announce(Notice::Call(EventType::CallStarted, call));
    }

    /// The callee's phone rings.
    pub fn ringing(&self, id: Uuid) {
        self.update(id, |call| {
            // The protocol has no "ringing" event type: subscribers see the
            // state change through a second CALL_STARTED.
            (call.state == CallState::Initiating).then(|| {
                call.state = CallState::Ringing;
                EventType::CallStarted
            })
        });
    }

    /// Both parties can talk.
    pub fn answered(&self, id: Uuid, codec: Option<String>) {
        if let Some(call) = self.update(id, |call| {
            call.state = CallState::Answered;
            call.answered_at = Some(Utc::now());
            call.codec = codec;
            Some(EventType::CallAnswered)
        }) {
            let setup = call.answered_at.unwrap_or(call.started_at) - call.started_at;
            self.metrics.setup.observe(setup.as_seconds_f64());
            info!(call_id = %id, codec = call.codec, "call answered");
            self.record(&call);
        }
    }

    /// One party put the other on hold, or took them back.
    pub fn held(&self, id: Uuid, held: bool) {
        self.update(id, |call| {
            let (from, to, event) = if held {
                (CallState::Answered, CallState::Held, EventType::CallHeld)
            } else {
                (CallState::Held, CallState::Answered, EventType::CallResumed)
            };
            (call.state == from).then(|| {
                call.state = to;
                event
            })
        });
    }

    /// Close a call.
    pub fn finish(&self, id: Uuid, end: CallEnd, quality: Option<SessionQuality>) {
        let Some((_, mut call)) = self.live.remove(&id) else {
            return;
        };
        self.metrics.active.set(self.live.len() as f64);
        let ended_at = Utc::now();
        call.ended_at = Some(ended_at);
        call.sip_status = end.status;
        call.end_reason = Some(end.reason);
        call.quality = quality;
        let event = match call.answered_at {
            Some(answered_at) => {
                call.state = CallState::Terminated;
                let duration = ended_at - answered_at;
                self.metrics.duration.observe(duration.as_seconds_f64());
                EventType::CallEnded
            }
            None => {
                call.state = CallState::Failed;
                EventType::CallFailed
            }
        };
        let outcome = outcome(&call);
        self.metrics.total.with_label_values(&[outcome]).inc();
        info!(
            call_id = %id,
            outcome,
            sip_status = call.sip_status,
            reason = call.end_reason,
            "call finished"
        );
        self.record(&call);
        self.announce(Notice::Call(event, call));
    }

    pub fn get(&self, id: Uuid) -> Option<CallInfo> {
        self.live.get(&id).map(|call| call.clone())
    }

    /// Live calls, oldest first.
    pub fn list(&self) -> Vec<CallInfo> {
        let mut calls: Vec<CallInfo> = self.live.iter().map(|call| call.clone()).collect();
        calls.sort_by_key(|call| (call.started_at, call.id));
        calls
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    fn update(
        &self,
        id: Uuid,
        change: impl FnOnce(&mut CallInfo) -> Option<EventType>,
    ) -> Option<CallInfo> {
        let mut entry = self.live.get_mut(&id)?;
        let event = change(&mut entry)?;
        let call = entry.clone();
        drop(entry);
        self.announce(Notice::Call(event, call.clone()));
        Some(call)
    }

    fn record(&self, call: &CallInfo) {
        let journal = self.journal_tx.lock();
        let Some(journal) = journal.as_ref() else {
            return;
        };
        let quality = call.quality.filter(|_| call.answered_at.is_some());
        let _ = journal.send(CallRecord {
            id: call.id,
            sip_call_id: call.sip_call_id.clone(),
            node: self.node.clone(),
            caller: call.caller.to_string(),
            callee: call.callee.to_string(),
            direction: match call.direction {
                CallDirection::Inbound => "inbound".into(),
                CallDirection::Outbound => "outbound".into(),
            },
            codec: call.codec.clone(),
            started_at: call.started_at,
            answered_at: call.answered_at,
            ended_at: call.ended_at,
            outcome: outcome(call).to_string(),
            sip_status: call.sip_status.map(i32::from),
            end_reason: call.end_reason.clone(),
            packet_loss_percent: quality.map(|q| q.packet_loss_percent()),
            jitter_ms: quality.map(|q| q.jitter_ms()),
            mos: quality.and_then(|q| q.mos()),
        });
    }
}

/// Outcome stored in the journal and used as metric label.
fn outcome(call: &CallInfo) -> &'static str {
    match (call.ended_at, call.answered_at, call.sip_status) {
        (None, ..) => "in_progress",
        (_, Some(_), _) => "completed",
        (_, _, Some(486 | 600)) => "busy",
        (_, _, Some(487)) => "cancelled",
        (_, _, Some(408 | 480)) => "no_answer",
        (_, _, Some(403 | 603)) => "rejected",
        _ => "failed",
    }
}

async fn publish_events(
    bus: EventBus,
    service: String,
    mut notices: mpsc::UnboundedReceiver<Notice>,
) {
    while let Some(notice) = notices.recv().await {
        let subject = notice.subject();
        if let Err(error) = bus.publish_proto(subject, notice.to_event(&service)).await {
            warn!(%error, subject, "event not published");
        }
    }
    if let Err(error) = bus.ping().await {
        warn!(%error, "last events may not have reached NATS");
    }
}

/// Records are written one after the other: the states of a call must reach the
/// database in order.
async fn write_journal(
    storage: Storage,
    errors: prometheus::Counter,
    mut records: mpsc::UnboundedReceiver<CallRecord>,
) {
    while let Some(record) = records.recv().await {
        let mut attempt = 1;
        while let Err(error) = storage.save_call(&record).await {
            if attempt == JOURNAL_ATTEMPTS {
                errors.inc();
                error!(%error, call_id = %record.id, outcome = record.outcome, "call record lost");
                break;
            }
            warn!(%error, call_id = %record.id, attempt, "call record not written, retrying");
            tokio::time::sleep(Duration::from_millis(200) * 2_u32.pow(attempt)).await;
            attempt += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls() -> (Arc<Calls>, Metrics) {
        let metrics = Metrics::new();
        let (calls, _) = Calls::new("node".into(), "test".into(), &metrics, None, None);
        (calls, metrics)
    }

    fn start(calls: &Calls) -> Uuid {
        let id = Uuid::new_v4();
        calls.start(
            id,
            "abc@host".into(),
            SipAddress::new("alice", "pbx"),
            SipAddress::new("bob", "pbx"),
            CallDirection::Inbound,
        );
        id
    }

    fn next(rx: &mut broadcast::Receiver<Notice>) -> (EventType, CallInfo) {
        match rx.try_recv().expect("a notice") {
            Notice::Call(event, call) => (event, call),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_answered_call_goes_through_every_state() {
        let (calls, metrics) = calls();
        let mut rx = calls.subscribe();
        let id = start(&calls);
        calls.ringing(id);
        calls.answered(id, Some("PCMU".into()));
        calls.held(id, true);
        calls.held(id, true); // repeated re-INVITE: no second event
        calls.held(id, false);
        calls.finish(id, CallEnd::hangup("caller hung up"), None);

        let seen: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .map(|notice| match notice {
                Notice::Call(event, call) => (event, call.state),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            seen,
            [
                (EventType::CallStarted, CallState::Initiating),
                (EventType::CallStarted, CallState::Ringing),
                (EventType::CallAnswered, CallState::Answered),
                (EventType::CallHeld, CallState::Held),
                (EventType::CallResumed, CallState::Answered),
                (EventType::CallEnded, CallState::Terminated),
            ]
        );
        assert!(calls.is_empty());
        let text = metrics.export();
        assert!(text.contains("voip_calls_active_total 0"), "{text}");
        assert!(
            text.contains("voip_calls_total{outcome=\"completed\"} 1"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn unanswered_calls_are_classified_by_status() {
        for (status, expected) in [
            (486, "busy"),
            (487, "cancelled"),
            (480, "no_answer"),
            (603, "rejected"),
            (503, "failed"),
        ] {
            let (calls, metrics) = calls();
            let mut rx = calls.subscribe();
            let id = start(&calls);
            calls.finish(id, CallEnd::failure(status, "x"), None);
            next(&mut rx);
            let (event, call) = next(&mut rx);
            assert_eq!(event, EventType::CallFailed);
            assert_eq!(outcome(&call), expected);
            assert!(metrics
                .export()
                .contains(&format!("voip_calls_total{{outcome=\"{expected}\"}} 1")));
        }
    }

    #[tokio::test]
    async fn finishing_twice_counts_once() {
        let (calls, metrics) = calls();
        let id = start(&calls);
        calls.finish(id, CallEnd::failure(486, "busy"), None);
        calls.finish(id, CallEnd::failure(503, "late"), None);
        assert!(metrics
            .export()
            .contains("voip_calls_total{outcome=\"busy\"} 1"));
        assert!(!metrics.export().contains("outcome=\"failed\""));
    }

    #[tokio::test]
    async fn events_carry_what_consumers_need() {
        let (calls, _) = calls();
        let mut rx = calls.subscribe();
        let id = start(&calls);
        calls.finish(id, CallEnd::failure(486, "Busy Here"), None);
        rx.try_recv().unwrap();
        let notice = rx.try_recv().unwrap();
        assert_eq!(notice.subject(), "voip.call.failed");
        let event = notice.to_event("signalling");
        assert_eq!(event.service, "signalling");
        assert_eq!(event.correlation_id, id.to_string());
        assert_eq!(event.metadata["sip_status"], "486");
        assert_eq!(event.metadata["caller"], "sip:alice@pbx");
    }
}
