//! Delivers the events of the SIP stack to the call they belong to.

use std::time::{Duration, Instant};

use dashmap::DashMap;
use rvoip_sip::{Event, SessionId};
use tokio::sync::mpsc;

/// Early signals nobody claimed are dropped after this delay.
const EARLY_SIGNAL_TTL: Duration = Duration::from_secs(60);

/// What a call needs to know about one of its SIP dialogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegSignal {
    Ringing,
    Answered,
    /// The phone put the other party on hold.
    Held,
    Resumed,
    /// The dialog is over. `status` is set when it was never answered.
    Gone {
        status: Option<u16>,
        reason: String,
    },
}

impl LegSignal {
    /// Translate a stack event, if it matters to calls.
    pub fn from_event(event: &Event) -> Option<(SessionId, Self)> {
        let gone = |status, reason: &str| Self::Gone {
            status,
            reason: reason.to_string(),
        };
        let (leg, signal) = match event {
            Event::CallProgress {
                call_id,
                status_code: 180..=189,
                ..
            } => (call_id, Self::Ringing),
            Event::CallAnswered { call_id, .. } => (call_id, Self::Answered),
            Event::RemoteCallOnHold { call_id } => (call_id, Self::Held),
            Event::RemoteCallResumed { call_id } => (call_id, Self::Resumed),
            Event::CallEnded { call_id, reason } => (call_id, gone(None, reason)),
            Event::CallCancelled { call_id } => (call_id, gone(Some(487), "cancelled")),
            Event::CallFailed {
                call_id,
                status_code,
                reason,
            } => (call_id, gone(Some(*status_code), reason)),
            _ => return None,
        };
        Some((leg.clone(), signal))
    }
}

/// Sending half given to the router by a call.
pub type LegSender = mpsc::UnboundedSender<(SessionId, LegSignal)>;

enum Slot {
    /// The leg exists in the stack but its call has not attached it yet.
    Early {
        since: Instant,
        signals: Vec<LegSignal>,
    },
    Attached(LegSender),
}

/// Routes signals by leg, keeping those that arrive before the call had time
/// to attach the leg.
#[derive(Default)]
pub struct LegRouter {
    slots: DashMap<SessionId, Slot>,
}

impl LegRouter {
    /// Deliver the signals of `leg` to `sender`, starting with the early ones.
    pub fn attach(&self, leg: &SessionId, sender: LegSender) {
        let previous = self
            .slots
            .insert(leg.clone(), Slot::Attached(sender.clone()));
        if let Some(Slot::Early { signals, .. }) = previous {
            for signal in signals {
                let _ = sender.send((leg.clone(), signal));
            }
        }
    }

    /// Forget a leg.
    pub fn detach(&self, leg: &SessionId) {
        self.slots.remove(leg);
    }

    /// Deliver or keep a signal.
    pub fn dispatch(&self, leg: SessionId, signal: LegSignal) {
        let mut slot = self
            .slots
            .entry(leg.clone())
            .or_insert_with(|| Slot::Early {
                since: Instant::now(),
                signals: Vec::new(),
            });
        match slot.value_mut() {
            Slot::Early { signals, .. } => signals.push(signal),
            Slot::Attached(sender) => {
                let _ = sender.send((leg, signal));
            }
        }
    }

    /// Drop the early signals that no call claimed, such as those of an
    /// INVITE answered with an authentication challenge.
    pub fn purge(&self) {
        self.slots.retain(|_, slot| match slot {
            Slot::Early { since, .. } => since.elapsed() < EARLY_SIGNAL_TTL,
            Slot::Attached(_) => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_signals_are_delivered_once_the_leg_is_attached() {
        let router = LegRouter::default();
        let leg = SessionId::from("leg".to_string());
        router.dispatch(leg.clone(), LegSignal::Ringing);
        let (tx, mut rx) = mpsc::unbounded_channel();
        router.attach(&leg, tx);
        router.dispatch(leg.clone(), LegSignal::Answered);

        assert_eq!(rx.try_recv().unwrap().1, LegSignal::Ringing);
        assert_eq!(rx.try_recv().unwrap().1, LegSignal::Answered);
        router.detach(&leg);
        assert!(router.slots.is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn only_events_that_matter_to_calls_are_translated() {
        let call_id = SessionId::from("leg".to_string());
        let trying = Event::CallProgress {
            call_id: call_id.clone(),
            status_code: 100,
            reason: "Trying".into(),
            sdp: None,
        };
        assert_eq!(LegSignal::from_event(&trying), None);
        let busy = Event::CallFailed {
            call_id: call_id.clone(),
            status_code: 486,
            reason: "Busy Here".into(),
        };
        assert_eq!(
            LegSignal::from_event(&busy),
            Some((
                call_id,
                LegSignal::Gone {
                    status: Some(486),
                    reason: "Busy Here".into()
                }
            ))
        );
    }
}
