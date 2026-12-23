use std::sync::Arc;

use dashmap::DashMap;
use time::OffsetDateTime;
use tracing::info;
use uuid::Uuid;

use crate::domain::{Call, CallEnd, CallQuality, CallState, Transfer};
use crate::ports::{CallEvent, Notice, Observer};

/// The live calls. Every change goes through here, so that metrics, events and
/// journal always tell the same story.
pub struct CallRegistry {
    live: DashMap<Uuid, Call>,
    observer: Arc<dyn Observer>,
}

impl CallRegistry {
    pub fn new(observer: Arc<dyn Observer>) -> Self {
        Self {
            live: DashMap::new(),
            observer,
        }
    }

    pub fn get(&self, id: Uuid) -> Option<Call> {
        self.live.get(&id).map(|call| call.clone())
    }

    /// Live calls, oldest first.
    pub fn list(&self) -> Vec<Call> {
        let mut calls: Vec<Call> = self.live.iter().map(|call| call.clone()).collect();
        calls.sort_by_key(|call| (call.started_at, call.id));
        calls
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub(super) fn start(&self, call: Call) {
        info!(call_id = %call.id, caller = %call.caller, callee = %call.callee, "call started");
        self.live.insert(call.id, call.clone());
        self.tell(CallEvent::Started, call);
    }

    /// The phone of the callee rings.
    pub(super) fn ringing(&self, id: Uuid) {
        self.update(id, |call| {
            (call.state == CallState::Initiating).then(|| {
                call.state = CallState::Ringing;
                CallEvent::Ringing
            })
        });
    }

    /// Both parties can talk.
    pub(super) fn answered(&self, id: Uuid, codec: Option<String>) {
        info!(call_id = %id, codec, "call answered");
        self.update(id, |call| {
            call.state = CallState::Answered;
            call.answered_at = Some(OffsetDateTime::now_utc());
            call.codec = codec;
            Some(CallEvent::Answered)
        });
    }

    /// One party put the other on hold, or took them back.
    pub(super) fn held(&self, id: Uuid, held: bool) {
        self.update(id, |call| {
            let (from, to, event) = if held {
                (CallState::Answered, CallState::Held, CallEvent::Held)
            } else {
                (CallState::Held, CallState::Answered, CallEvent::Resumed)
            };
            (call.state == from).then(|| {
                call.state = to;
                event
            })
        });
    }

    /// Someone took the place of a party.
    pub(super) fn transferred(&self, id: Uuid, transfer: Transfer, codec: Option<String>) {
        info!(call_id = %id, by = %transfer.by, to = %transfer.to, "call transferred");
        self.update(id, |call| {
            call.transfer = Some(transfer);
            call.codec = codec;
            Some(CallEvent::Transferred)
        });
    }

    pub(super) fn finish(&self, id: Uuid, end: CallEnd, quality: Option<CallQuality>) {
        let Some((_, mut call)) = self.live.remove(&id) else {
            return;
        };
        call.ended_at = Some(OffsetDateTime::now_utc());
        call.sip_status = end.status;
        call.end_reason = Some(end.reason);
        call.quality = quality;
        let event = if call.answered_at.is_some() {
            call.state = CallState::Terminated;
            CallEvent::Ended
        } else {
            call.state = CallState::Failed;
            CallEvent::Failed
        };
        info!(
            call_id = %id,
            outcome = call.outcome(),
            sip_status = call.sip_status,
            reason = call.end_reason,
            "call finished"
        );
        self.tell(event, call);
    }

    fn tell(&self, event: CallEvent, call: Call) {
        self.observer.notify(&Notice::Call(event, Box::new(call)));
    }

    fn update(&self, id: Uuid, change: impl FnOnce(&mut Call) -> Option<CallEvent>) {
        let changed = self.live.get_mut(&id).and_then(|mut call| {
            let event = change(&mut call)?;
            Some((event, call.clone()))
        });
        if let Some((event, call)) = changed {
            self.tell(event, call);
        }
    }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;

    use super::*;
    use crate::domain::{Address, CallOrigin};

    #[derive(Default)]
    struct Story(Mutex<Vec<(CallEvent, CallState)>>);

    impl Observer for Story {
        fn notify(&self, notice: &Notice) {
            if let Notice::Call(event, call) = notice {
                self.0.lock().push((*event, call.state));
            }
        }
    }

    fn registry() -> (CallRegistry, Arc<Story>, Uuid) {
        let story = Arc::new(Story::default());
        let registry = CallRegistry::new(story.clone());
        let id = Uuid::new_v4();
        let (alice, bob) = (Address::new("alice", "pbx"), Address::new("bob", "pbx"));
        registry.start(Call::new(id, "abc".into(), alice, bob, CallOrigin::Phone));
        (registry, story, id)
    }

    #[test]
    fn an_answered_call_goes_through_every_state() {
        let (registry, story, id) = registry();
        registry.ringing(id);
        registry.ringing(id); // a second phone rings
        registry.answered(id, Some("PCMU".into()));
        registry.held(id, true);
        registry.held(id, true); // repeated by the phone
        registry.held(id, false);
        registry.finish(id, CallEnd::hang_up("caller hung up"), None);
        assert_eq!(
            *story.0.lock(),
            [
                (CallEvent::Started, CallState::Initiating),
                (CallEvent::Ringing, CallState::Ringing),
                (CallEvent::Answered, CallState::Answered),
                (CallEvent::Held, CallState::Held),
                (CallEvent::Resumed, CallState::Answered),
                (CallEvent::Ended, CallState::Terminated),
            ]
        );
        assert!(registry.is_empty());
    }

    #[test]
    fn a_call_finishes_once() {
        let (registry, story, id) = registry();
        registry.finish(id, CallEnd::failure(486, "busy"), None);
        registry.finish(id, CallEnd::failure(503, "late"), None);
        assert_eq!(story.0.lock().len(), 2);
        assert_eq!(story.0.lock()[1], (CallEvent::Failed, CallState::Failed));
    }
}
