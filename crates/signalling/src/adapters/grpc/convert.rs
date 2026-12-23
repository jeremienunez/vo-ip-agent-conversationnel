use time::OffsetDateTime;

use voip_common::dates::to_timestamp;
use voip_common::proto::common as common_pb;
use voip_common::proto::sip as pb;
use voip_common::VoipError;
use voip_core::domain::{Address, Call, CallOrigin, CallQuality, CallState, HomeDomain, Phone};
use voip_core::CoreError;

pub fn call(call: Call) -> pb::Call {
    let duration = call.answered_at.map(|answered_at| {
        let elapsed = call.ended_at.unwrap_or_else(OffsetDateTime::now_utc) - answered_at;
        prost_types::Duration {
            seconds: elapsed.whole_seconds(),
            nanos: elapsed.subsec_nanoseconds(),
        }
    });
    let (transferred_by, transferred_to) = match call.transfer {
        Some(transfer) => (Some(uri(transfer.by)), Some(uri(transfer.to))),
        None => (None, None),
    };
    pb::Call {
        call_id: Some(common_pb::CallId {
            id: call.id.to_string(),
            sip_call_id: call.sip_call_id,
            correlation_id: call.id.to_string(),
        }),
        from: Some(uri(call.caller)),
        to: Some(uri(call.callee)),
        state: state(call.state).into(),
        direction: match call.origin {
            CallOrigin::Phone => pb::CallDirection::DirectionInbound,
            CallOrigin::Api => pb::CallDirection::DirectionOutbound,
        }
        .into(),
        started_at: Some(to_timestamp(call.started_at)),
        answered_at: call.answered_at.map(to_timestamp),
        duration,
        codecs: codecs(call.codec),
        qos: call.quality.map(quality),
        transferred_by,
        transferred_to,
        on_line: Vec::new(),
    }
}

pub fn state(state: CallState) -> pb::CallState {
    match state {
        CallState::Initiating => pb::CallState::StateInitiating,
        CallState::Ringing => pb::CallState::StateRinging,
        CallState::Answered => pb::CallState::StateAnswered,
        CallState::Held => pb::CallState::StateHeld,
        CallState::Terminated => pb::CallState::StateTerminated,
        CallState::Failed => pb::CallState::StateFailed,
    }
}

pub fn codecs(name: Option<String>) -> Vec<common_pb::Codec> {
    let codec = |name| common_pb::Codec {
        name,
        ..Default::default()
    };
    name.map(codec).into_iter().collect()
}

pub fn registration(phone: Phone, home: &HomeDomain) -> pb::Registration {
    pb::Registration {
        id: phone.id.to_string(),
        uri: Some(uri(home.address_of(&phone.user))),
        contact: phone.contact.uri,
        registered_at: Some(to_timestamp(phone.registered_at)),
        expires_at: Some(to_timestamp(phone.expires_at)),
        user_agent: phone.contact.user_agent.unwrap_or_default(),
        source_ip: phone.contact.source.ip().to_string(),
    }
}

/// Refusals of the call service, as errors of the platform.
pub fn error(error: CoreError) -> VoipError {
    match error {
        CoreError::UnknownCall(id) => VoipError::NotFound(format!("call {id}")),
        CoreError::Unreachable { status, reason } => VoipError::Sip {
            code: status,
            reason,
        },
        CoreError::WrongStage(reason) => VoipError::Conflict(reason.into()),
        CoreError::Stopping => VoipError::Unavailable(error.to_string()),
    }
}

fn uri(address: Address) -> common_pb::SipUri {
    common_pb::SipUri {
        user: address.user,
        domain: address.host,
        ..Default::default()
    }
}

fn quality(quality: CallQuality) -> common_pb::QosMetrics {
    common_pb::QosMetrics {
        jitter_ms: quality.jitter_ms(),
        packet_loss_percent: quality.packet_loss_percent(),
        mos: quality.mos().unwrap_or_default(),
        packets_sent: quality.caller.packets_sent + quality.callee.packets_sent,
        packets_received: quality.caller.packets_received + quality.callee.packets_received,
        ..Default::default()
    }
}
