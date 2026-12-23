use std::collections::HashMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use voip_common::proto::common::{Event, EventType};
use voip_common::telemetry::current_trace_id;
use voip_core::domain::{Call, Phone};
use voip_core::ports::{CallEvent, Notice, RegistrationEvent};

/// Name of an event in the contract shared with the other services.
pub fn event_type(notice: &Notice) -> EventType {
    match notice {
        Notice::Call(event, _) => match event {
            // The contract has no "ringing": subscribers see the change of
            // state through a second CALL_STARTED.
            CallEvent::Started | CallEvent::Ringing => EventType::CallStarted,
            CallEvent::Answered => EventType::CallAnswered,
            CallEvent::Held => EventType::CallHeld,
            CallEvent::Resumed => EventType::CallResumed,
            CallEvent::Transferred => EventType::CallTransferred,
            CallEvent::Ended => EventType::CallEnded,
            CallEvent::Failed => EventType::CallFailed,
        },
        Notice::Registration(event, _) => match event {
            RegistrationEvent::Registered => EventType::RegistrationSuccess,
            RegistrationEvent::Expired => EventType::RegistrationExpired,
        },
    }
}

/// The event, as `service` publishes it.
pub fn to_event(notice: &Notice, service: &str) -> Event {
    let (correlation_id, details) = match notice {
        Notice::Call(_, call) => (call.id, describe_call(call)),
        Notice::Registration(_, phone) => (phone.id, describe_phone(phone)),
    };
    let mut metadata: HashMap<String, String> = details
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    metadata.insert("trace_id".into(), current_trace_id());
    Event {
        id: Uuid::now_v7().to_string(),
        r#type: event_type(notice).into(),
        timestamp: Some(timestamp(Utc::now())),
        service: service.to_string(),
        correlation_id: correlation_id.to_string(),
        metadata,
        payload: Vec::new(),
    }
}

/// Protobuf form of a date.
pub fn timestamp(date: DateTime<Utc>) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: date.timestamp(),
        nanos: i32::try_from(date.timestamp_subsec_nanos()).unwrap_or_default(),
    }
}

fn describe_call(call: &Call) -> Vec<(&'static str, String)> {
    let mut details = vec![
        ("call_id", call.id.to_string()),
        ("sip_call_id", call.sip_call_id.clone()),
        ("caller", call.caller.to_string()),
        ("callee", call.callee.to_string()),
    ];
    if let Some(transfer) = &call.transfer {
        details.push(("transferred_by", transfer.by.to_string()));
        details.push(("transferred_to", transfer.to.to_string()));
    }
    if let Some(status) = call.sip_status {
        details.push(("sip_status", status.to_string()));
    }
    if let Some(reason) = &call.end_reason {
        details.push(("reason", reason.clone()));
    }
    if let (Some(answered), Some(ended)) = (call.answered_at, call.ended_at) {
        let duration = (ended - answered).num_milliseconds();
        details.push(("duration_ms", duration.to_string()));
    }
    details
}

fn describe_phone(phone: &Phone) -> Vec<(&'static str, String)> {
    vec![
        ("registration_id", phone.id.to_string()),
        ("user", phone.user.clone()),
        ("source_ip", phone.contact.source.ip().to_string()),
        ("expires_at", phone.expires_at.to_rfc3339()),
    ]
}

#[cfg(test)]
mod tests {
    use voip_core::domain::{Address, CallOrigin, Transfer};

    use super::*;

    #[test]
    fn events_carry_what_consumers_need() {
        let id = Uuid::new_v4();
        let address = |user| Address::new(user, "pbx");
        let mut call = Call::new(
            id,
            "abc@phone".into(),
            address("alice"),
            address("bob"),
            CallOrigin::Phone,
        );
        call.sip_status = Some(486);
        call.transfer = Some(Transfer {
            by: address("bob"),
            to: address("carol"),
        });
        let notice = Notice::Call(CallEvent::Failed, Box::new(call));
        let event = to_event(&notice, "signalling");
        assert_eq!(event.r#type(), EventType::CallFailed);
        assert_eq!(event.service, "signalling");
        assert_eq!(event.correlation_id, id.to_string());
        assert_eq!(event.metadata["sip_status"], "486");
        assert_eq!(event.metadata["caller"], "sip:alice@pbx");
        assert_eq!(event.metadata["transferred_to"], "sip:carol@pbx");
        assert!(event.metadata.contains_key("trace_id"));
    }
}
