use std::pin::Pin;

use time::OffsetDateTime;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tokio_stream::{Stream, StreamExt};
use tonic::Status;
use uuid::Uuid;

use voip_common::dates::to_timestamp;
use voip_common::proto::common as common_pb;
use voip_common::proto::sip as pb;
use voip_common::proto::sip::invite_event::Event as Progress;
use voip_core::domain::{Call, CallState, HomeDomain};
use voip_core::ports::Notice;

use super::convert;
use crate::adapters::observers::{event_type, to_event};

pub type EventStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

/// Tell how a call that was just placed goes, until it is answered or fails.
pub fn call_progress(
    id: Uuid,
    mut notices: broadcast::Receiver<Notice>,
) -> EventStream<pb::InviteEvent> {
    let (progress, stream) = mpsc::channel(8);
    tokio::spawn(async move {
        let started = Progress::Progress(pb::InviteProgress {
            message: "initiating".into(),
            code: 100,
        });
        if progress.send(Ok(invite_event(id, started))).await.is_err() {
            return;
        }
        loop {
            let call = match notices.recv().await {
                Ok(Notice::Call(_, call)) if call.id == id => *call,
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let lost = Status::data_loss("events were lost");
                    let _ = progress.send(Err(lost)).await;
                    return;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            };
            let Some((event, last)) = step(call) else {
                continue;
            };
            let sent = progress.send(Ok(invite_event(id, event))).await;
            if last || sent.is_err() {
                return;
            }
        }
    });
    Box::pin(ReceiverStream::new(stream))
}

/// What a state means for the one who placed the call, and whether it is the
/// last one they follow.
fn step(call: Call) -> Option<(Progress, bool)> {
    match call.state {
        CallState::Initiating => None,
        CallState::Ringing => Some((Progress::Ringing(pb::InviteRinging::default()), false)),
        CallState::Failed => {
            let failure = pb::InviteFailed {
                sip_code: call.sip_status.unwrap_or_default().into(),
                reason: call.end_reason.unwrap_or_default(),
            };
            Some((Progress::Failed(failure), true))
        }
        CallState::Answered | CallState::Held | CallState::Terminated => {
            let answer = pb::InviteAnswer {
                sdp_answer: String::new(),
                codecs: convert::codecs(call.codec),
            };
            Some((Progress::Answer(answer), true))
        }
    }
}

/// Everything that happens and that one of the `filters` accepts.
pub fn events(
    notices: broadcast::Receiver<Notice>,
    filters: Vec<pb::EventFilter>,
    service: String,
    home: HomeDomain,
) -> EventStream<pb::SipEvent> {
    let stream = BroadcastStream::new(notices).filter_map(move |notice| {
        let notice = match notice {
            Ok(notice) => notice,
            Err(BroadcastStreamRecvError::Lagged(count)) => {
                return Some(Err(Status::data_loss(format!("{count} events were lost"))))
            }
        };
        if !filters.is_empty() && !filters.iter().any(|filter| accepts(filter, &notice)) {
            return None;
        }
        let event = Some(to_event(&notice, &service));
        let payload = match notice {
            Notice::Call(_, call) => pb::sip_event::Payload::Call(Box::new(convert::call(*call))),
            Notice::Registration(_, phone) => {
                pb::sip_event::Payload::Registration(Box::new(convert::registration(phone, &home)))
            }
        };
        Some(Ok(pb::SipEvent {
            event,
            payload: Some(payload),
        }))
    });
    Box::pin(stream)
}

/// Every criterion present in the filter must match.
fn accepts(filter: &pb::EventFilter, notice: &Notice) -> bool {
    let users: Vec<&str> = match notice {
        Notice::Call(_, call) => parties(call),
        Notice::Registration(_, phone) => vec![&phone.user],
    };
    let kind = i32::from(event_type(notice));
    let mut wanted = filter.user_filters.iter();
    (filter.event_types.is_empty() || filter.event_types.contains(&kind))
        && (filter.user_filters.is_empty() || wanted.any(|user| users.contains(&user.as_str())))
}

/// Users who take or took part in a call.
pub fn parties(call: &Call) -> Vec<&str> {
    let mut users = vec![call.caller.user.as_str(), call.callee.user.as_str()];
    if let Some(transfer) = &call.transfer {
        users.push(&transfer.to.user);
    }
    users
}

fn invite_event(id: Uuid, event: Progress) -> pb::InviteEvent {
    pb::InviteEvent {
        event: Some(event),
        call_id: Some(common_pb::CallId {
            id: id.to_string(),
            sip_call_id: id.to_string(),
            correlation_id: id.to_string(),
        }),
        timestamp: Some(to_timestamp(OffsetDateTime::now_utc())),
    }
}
