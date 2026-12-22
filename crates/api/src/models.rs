//! JSON documents of the API.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use voip_common::proto::common::{SipUri, Timestamp};
use voip_common::proto::sip as pb;
use voip_common::storage::CallRecord;
use voip_common::types::{PageInfo, PageRequest};

use crate::error::ApiError;

const MAX_PAGE_SIZE: u32 = 200;

/// `?page=1&page_size=20`
#[derive(Debug, Deserialize)]
pub struct PageQuery {
    page: Option<u32>,
    page_size: Option<u32>,
}

impl TryFrom<PageQuery> for PageRequest {
    type Error = ApiError;

    fn try_from(query: PageQuery) -> Result<Self, ApiError> {
        let defaults = Self::default();
        let page = query.page.unwrap_or(defaults.page);
        let page_size = query.page_size.unwrap_or(defaults.page_size);
        if page == 0 || page_size == 0 || page_size > MAX_PAGE_SIZE {
            return Err(ApiError::invalid(format!(
                "page starts at 1 and page_size goes from 1 to {MAX_PAGE_SIZE}"
            )));
        }
        Ok(Self {
            page,
            page_size,
            ..defaults
        })
    }
}

/// One page of a list.
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: PageInfo,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCall {
    /// SIP username whose phones ring first.
    pub from: String,
    /// SIP username to call next.
    pub to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDeviceBody {
    pub username: String,
    pub password: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Quality {
    pub packet_loss_percent: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub mos: Option<f64>,
}

/// A call, live or from the journal.
#[derive(Debug, Serialize)]
pub struct CallView {
    pub id: String,
    pub sip_call_id: String,
    pub from: String,
    pub to: String,
    pub direction: String,
    /// `initiating`, `ringing`, `answered` or `held` while the call is live;
    /// its outcome afterwards.
    pub state: String,
    pub started_at: Option<String>,
    pub answered_at: Option<String>,
    pub ended_at: Option<String>,
    pub duration_seconds: Option<f64>,
    pub codec: Option<String>,
    pub sip_status: Option<i32>,
    pub end_reason: Option<String>,
    pub quality: Option<Quality>,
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
            from: uri(call.from),
            to: uri(call.to),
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
            let end = call.ended_at.unwrap_or_else(chrono::Utc::now);
            (end - answered_at).as_seconds_f64()
        });
        let measured =
            call.packet_loss_percent.is_some() || call.jitter_ms.is_some() || call.mos.is_some();
        Self {
            id: call.id.to_string(),
            sip_call_id: call.sip_call_id,
            from: call.caller,
            to: call.callee,
            direction: call.direction,
            state: call.outcome,
            started_at: Some(call.started_at.to_rfc3339()),
            answered_at: call.answered_at.map(|date| date.to_rfc3339()),
            ended_at: call.ended_at.map(|date| date.to_rfc3339()),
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

#[derive(Debug, Serialize)]
pub struct RegistrationView {
    pub id: String,
    pub user: String,
    pub contact: String,
    pub source_ip: String,
    pub user_agent: Option<String>,
    pub registered_at: Option<String>,
    pub expires_at: Option<String>,
}

impl From<pb::Registration> for RegistrationView {
    fn from(registration: pb::Registration) -> Self {
        Self {
            id: registration.id,
            user: registration.uri.unwrap_or_default().user,
            contact: registration.contact,
            source_ip: registration.source_ip,
            user_agent: Some(registration.user_agent).filter(|agent| !agent.is_empty()),
            registered_at: date(registration.registered_at),
            expires_at: date(registration.expires_at),
        }
    }
}

/// Convert the page description of a gRPC answer.
pub fn page_info(info: Option<voip_common::proto::common::PageInfo>) -> PageInfo {
    let info = info.unwrap_or_default();
    PageInfo {
        page: info.page,
        page_size: info.page_size,
        total_pages: info.total_pages,
        total_items: info.total_items,
        has_next: info.has_next,
        has_previous: info.has_previous,
    }
}

/// Parse an identifier found in a URL.
pub fn parse_id(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| ApiError::invalid("the identifier is not a UUID"))
}

fn uri(uri: Option<SipUri>) -> String {
    let uri = uri.unwrap_or_default();
    format!("sip:{}@{}", uri.user, uri.domain)
}

/// RFC 3339 form of a protobuf date.
pub fn date(timestamp: Option<Timestamp>) -> Option<String> {
    let timestamp = timestamp?;
    let nanos = u32::try_from(timestamp.nanos).ok()?;
    chrono::DateTime::from_timestamp(timestamp.seconds, nanos).map(|date| date.to_rfc3339())
}
