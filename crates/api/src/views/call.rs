use serde::Serialize;
use time::OffsetDateTime;

use voip_common::dates::rfc3339;
use voip_common::proto::common::SipUri;
use voip_common::proto::sip as pb;
use voip_common::storage::CallRecord;

use super::date;

/// A call, live or from the journal.
#[derive(Debug, Serialize)]
pub struct CallView {
    id: String,
    sip_call_id: String,
    from: String,
    to: String,
    /// Who took the place of one of the parties, after a transfer.
    transferred_to: Option<String>,
    direction: String,
    /// `initiating`, `ringing`, `answered` or `held` while the call is live;
    /// its outcome afterwards.
    state: String,
    started_at: Option<String>,
    answered_at: Option<String>,
    ended_at: Option<String>,
    duration_seconds: Option<f64>,
    codec: Option<String>,
    sip_status: Option<i32>,
    end_reason: Option<String>,
    quality: Option<Quality>,
}

#[derive(Debug, Serialize)]
struct Quality {
    packet_loss_percent: Option<f64>,
    jitter_ms: Option<f64>,
    mos: Option<f64>,
}

impl CallView {
    /// Subscribers who take or took part in the call.
    pub fn users(&self) -> Vec<&str> {
        [
            Some(&self.from),
            Some(&self.to),
            self.transferred_to.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|uri| user_of(uri))
        .collect()
    }
}

impl From<pb::Call> for CallView {
    fn from(call: pb::Call) -> Self {
        let state = match call.state() {
            pb::CallState::StateUnknown => "unknown",
            pb::CallState::StateInitiating => "initiating",
            pb::CallState::StateRinging => "ringing",
            pb::CallState::StateAnswered => "answered",
            pb::CallState::StateHeld => "held",
            pb::CallState::StateTransferring => "transferring",
            pb::CallState::StateTerminated => "terminated",
            pb::CallState::StateFailed => "failed",
        };
        let direction = match call.direction() {
            pb::CallDirection::DirectionOutbound => "outbound",
            _ => "inbound",
        };
        let id = call.call_id.unwrap_or_default();
        Self {
            id: id.id,
            sip_call_id: id.sip_call_id,
            from: uri(call.from.unwrap_or_default()),
            to: uri(call.to.unwrap_or_default()),
            transferred_to: call.transferred_to.map(uri),
            direction: direction.into(),
            state: state.into(),
            started_at: date(call.started_at),
            answered_at: date(call.answered_at),
            ended_at: None,
            duration_seconds: call
                .duration
                .map(|d| d.seconds as f64 + f64::from(d.nanos) / 1e9),
            codec: call.codecs.into_iter().next().map(|codec| codec.name),
            sip_status: None,
            end_reason: None,
            quality: call.qos.map(|qos| Quality {
                packet_loss_percent: Some(qos.packet_loss_percent),
                jitter_ms: Some(qos.jitter_ms),
                // Protobuf has no null: zero means "not measured".
                mos: Some(qos.mos).filter(|mos| *mos > 0.0),
            }),
        }
    }
}

impl From<CallRecord> for CallView {
    fn from(call: CallRecord) -> Self {
        let duration = call.answered_at.map(|answered_at| {
            let end = call.ended_at.unwrap_or_else(OffsetDateTime::now_utc);
            (end - answered_at).as_seconds_f64()
        });
        let measured =
            call.packet_loss_percent.is_some() || call.jitter_ms.is_some() || call.mos.is_some();
        Self {
            id: call.id.to_string(),
            sip_call_id: call.sip_call_id,
            from: call.caller,
            to: call.callee,
            transferred_to: call.transferred_to,
            direction: call.direction,
            state: call.outcome,
            started_at: Some(rfc3339(call.started_at)),
            answered_at: call.answered_at.map(rfc3339),
            ended_at: call.ended_at.map(rfc3339),
            duration_seconds: duration,
            codec: call.codec,
            sip_status: call.sip_status,
            end_reason: call.end_reason,
            quality: measured.then_some(Quality {
                packet_loss_percent: call.packet_loss_percent,
                jitter_ms: call.jitter_ms,
                mos: call.mos,
            }),
        }
    }
}

fn uri(uri: SipUri) -> String {
    format!("sip:{}@{}", uri.user, uri.domain)
}

/// `sip:alice@pbx` → `alice`
fn user_of(uri: &str) -> &str {
    let address = uri.trim_start_matches("sip:");
    address.split('@').next().unwrap_or_default()
}
