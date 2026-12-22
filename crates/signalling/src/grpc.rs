//! gRPC control interface (`voip.sip.SipService`).
//!
//! It is meant for the other services of the platform, which prove who they are
//! with `INTERNAL_GRPC_TOKEN`. The REST API is the public entry point.

// The size of `Status` is tonic's choice, and its traits impose it.
#![allow(clippy::result_large_err)]

use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::mpsc;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status};
use uuid::Uuid;

use voip_common::proto::common as common_pb;
use voip_common::proto::sip as pb;
use voip_common::proto::sip::sip_service_server::SipService;
use voip_common::storage::validate_sip_username;
use voip_common::types::{PageInfo, PageRequest};
use voip_media::{MediaRelay, SessionQuality};

use crate::calls::{timestamp, CallDirection, CallInfo, CallState, Calls, Notice};
use crate::engine::CallEngine;
use crate::location::{Binding, LocationService};
use crate::uri::SipAddress;

const MAX_PAGE_SIZE: u32 = 200;

/// Implementation of the control interface.
pub struct ControlApi {
    pub engine: Arc<CallEngine>,
    pub calls: Arc<Calls>,
    pub location: Arc<LocationService>,
    pub relay: Arc<MediaRelay>,
    pub service_name: String,
    pub started_at: DateTime<Utc>,
}

type EventStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

impl ControlApi {
    fn subscriber(
        &self,
        field: &str,
        uri: Option<common_pb::SipUri>,
    ) -> Result<SipAddress, Status> {
        let uri = uri.ok_or_else(|| Status::invalid_argument(format!("{field} is required")))?;
        validate_sip_username(&uri.user)
            .map_err(|error| Status::invalid_argument(format!("{field}: {error}")))?;
        if uri.domain.is_empty() {
            Ok(self.engine.address_of(&uri.user))
        } else {
            Ok(SipAddress::new(uri.user, uri.domain))
        }
    }

    fn end_call(&self, id: Option<common_pb::CallId>, reason: &str) -> Result<(), Status> {
        let reason = if reason.is_empty() {
            "requested by the API"
        } else {
            reason
        };
        self.engine
            .hang_up(call_id(id)?, reason)
            .map_err(|error| error.to_status())
    }
}

#[tonic::async_trait]
impl SipService for ControlApi {
    type InviteStream = EventStream<pb::InviteEvent>;
    type SubscribeStream = EventStream<pb::SipEvent>;

    async fn register(
        &self,
        _: Request<pb::RegisterRequest>,
    ) -> Result<Response<pb::RegisterResponse>, Status> {
        Err(Status::unimplemented("phones register over SIP"))
    }

    async fn unregister(
        &self,
        request: Request<pb::UnregisterRequest>,
    ) -> Result<Response<pb::UnregisterResponse>, Status> {
        let id = parse_id(&request.into_inner().registration_id)?;
        self.location
            .unregister_id(id)
            .ok_or_else(|| Status::not_found(format!("registration {id}")))?;
        Ok(Response::new(pb::UnregisterResponse {
            success: true,
            error: None,
        }))
    }

    /// Put two subscribers in communication. The stream follows the call until
    /// it is answered or fails; closing it does not end the call.
    async fn invite(
        &self,
        request: Request<pb::InviteRequest>,
    ) -> Result<Response<Self::InviteStream>, Status> {
        let request = request.into_inner();
        if !request.sdp_offer.is_empty() {
            return Err(Status::invalid_argument(
                "sdp_offer is not supported: the media stays between the phones and the relay",
            ));
        }
        let caller = self.subscriber("from", request.from)?;
        let callee = self.subscriber("to", request.to)?;

        // Subscribe first, so that no event of the call can be missed.
        let mut notices = self.calls.subscribe();
        let id = self
            .engine
            .originate(caller, callee)
            .await
            .map_err(|error| error.to_status())?;

        let (tx, rx) = mpsc::channel(8);
        let progress = pb::invite_event::Event::Progress(pb::InviteProgress {
            message: "initiating".into(),
            code: 100,
        });
        let _ = tx.send(Ok(invite_event(id, progress))).await;
        tokio::spawn(async move {
            loop {
                let call = match notices.recv().await {
                    Ok(Notice::Call(_, call)) if call.id == id => call,
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let _ = tx.send(Err(Status::data_loss("events were lost"))).await;
                        return;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                let (event, last) = match call.state {
                    CallState::Initiating => continue,
                    CallState::Ringing => (
                        pb::invite_event::Event::Ringing(pb::InviteRinging::default()),
                        false,
                    ),
                    CallState::Failed => (
                        pb::invite_event::Event::Failed(pb::InviteFailed {
                            sip_code: call.sip_status.unwrap_or_default().into(),
                            reason: call.end_reason.unwrap_or_default(),
                        }),
                        true,
                    ),
                    _ => (
                        pb::invite_event::Event::Answer(pb::InviteAnswer {
                            sdp_answer: String::new(),
                            codecs: codecs(call.codec),
                        }),
                        true,
                    ),
                };
                if tx.send(Ok(invite_event(id, event))).await.is_err() || last {
                    return;
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn answer(
        &self,
        _: Request<pb::AnswerRequest>,
    ) -> Result<Response<pb::AnswerResponse>, Status> {
        Err(Status::unimplemented("calls are answered by the phones"))
    }

    async fn bye(
        &self,
        request: Request<pb::ByeRequest>,
    ) -> Result<Response<pb::ByeResponse>, Status> {
        let request = request.into_inner();
        self.end_call(request.call_id, &request.reason)?;
        Ok(Response::new(pb::ByeResponse {
            success: true,
            error: None,
        }))
    }

    async fn cancel(
        &self,
        request: Request<pb::CancelRequest>,
    ) -> Result<Response<pb::CancelResponse>, Status> {
        let request = request.into_inner();
        self.end_call(request.call_id, &request.reason)?;
        Ok(Response::new(pb::CancelResponse {
            success: true,
            error: None,
        }))
    }

    async fn transfer(
        &self,
        _: Request<pb::TransferRequest>,
    ) -> Result<Response<pb::TransferResponse>, Status> {
        Err(Status::unimplemented("call transfer is not available yet"))
    }

    async fn hold(
        &self,
        _: Request<pb::HoldRequest>,
    ) -> Result<Response<pb::HoldResponse>, Status> {
        Err(Status::unimplemented("calls are put on hold by the phones"))
    }

    async fn resume(
        &self,
        _: Request<pb::ResumeRequest>,
    ) -> Result<Response<pb::ResumeResponse>, Status> {
        Err(Status::unimplemented("calls are resumed by the phones"))
    }

    async fn list_registrations(
        &self,
        request: Request<pb::ListRegistrationsRequest>,
    ) -> Result<Response<pb::ListRegistrationsResponse>, Status> {
        let request = request.into_inner();
        let mut bindings = self.location.all();
        if !request.filter_user.is_empty() {
            bindings.retain(|binding| binding.user == request.filter_user);
        }
        let (bindings, page_info) = paginate(bindings, request.page);
        Ok(Response::new(pb::ListRegistrationsResponse {
            registrations: bindings
                .into_iter()
                .map(|binding| registration_to_proto(binding, &self.engine))
                .collect(),
            page_info: Some(page_info),
        }))
    }

    async fn list_calls(
        &self,
        request: Request<pb::ListCallsRequest>,
    ) -> Result<Response<pb::ListCallsResponse>, Status> {
        let request = request.into_inner();
        let mut calls = self.calls.list();
        if request.filter_state() != pb::CallState::StateUnknown {
            calls.retain(|call| state_to_proto(call.state) == request.filter_state());
        }
        if !request.filter_user.is_empty() {
            calls.retain(|call| {
                call.caller.user == request.filter_user || call.callee.user == request.filter_user
            });
        }
        let (calls, page_info) = paginate(calls, request.page);
        let mut live = Vec::with_capacity(calls.len());
        for call in calls {
            live.push(self.live_call(call).await);
        }
        Ok(Response::new(pb::ListCallsResponse {
            calls: live,
            page_info: Some(page_info),
        }))
    }

    async fn get_call(
        &self,
        request: Request<pb::GetCallRequest>,
    ) -> Result<Response<pb::Call>, Status> {
        let id = call_id(request.into_inner().call_id)?;
        let call = self
            .calls
            .get(id)
            .ok_or_else(|| Status::not_found(format!("call {id}")))?;
        Ok(Response::new(self.live_call(call).await))
    }

    async fn get_stats(
        &self,
        _: Request<pb::GetStatsRequest>,
    ) -> Result<Response<pb::GetStatsResponse>, Status> {
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Ok(Response::new(pb::GetStatsResponse {
            active_calls: count(self.calls.len()),
            registrations: count(self.location.all().len()),
            media_sessions: count(self.relay.active_sessions()),
            started_at: Some(timestamp(self.started_at)),
        }))
    }

    async fn subscribe(
        &self,
        request: Request<pb::SubscribeRequest>,
    ) -> Result<Response<Self::SubscribeStream>, Status> {
        let filters = request.into_inner().filters;
        let service = self.service_name.clone();
        let engine = Arc::clone(&self.engine);
        let stream = BroadcastStream::new(self.calls.subscribe()).filter_map(move |notice| {
            let notice = match notice {
                Ok(notice) => notice,
                Err(BroadcastStreamRecvError::Lagged(count)) => {
                    return Some(Err(Status::data_loss(format!("{count} events were lost"))))
                }
            };
            if !filters.is_empty() && !filters.iter().any(|filter| accepts(filter, &notice)) {
                return None;
            }
            let event = Some(notice.to_event(&service));
            let payload = match notice {
                Notice::Call(_, call) => pb::sip_event::Payload::Call(call_to_proto(call)),
                Notice::Registration(_, binding) => {
                    pb::sip_event::Payload::Registration(registration_to_proto(binding, &engine))
                }
            };
            Some(Ok(pb::SipEvent {
                event,
                payload: Some(payload),
            }))
        });
        Ok(Response::new(Box::pin(stream)))
    }
}

impl ControlApi {
    /// Complete a live call with the quality measured so far.
    async fn live_call(&self, mut call: CallInfo) -> pb::Call {
        if call.quality.is_none() {
            call.quality = self.relay.quality(call.id).await;
        }
        call_to_proto(call)
    }
}

/// Every criterion present in the filter must match.
fn accepts(filter: &pb::EventFilter, notice: &Notice) -> bool {
    let users: Vec<&str> = match notice {
        Notice::Call(_, call) => vec![&call.caller.user, &call.callee.user],
        Notice::Registration(_, binding) => vec![&binding.user],
    };
    let event_type = i32::from(notice.event_type());
    (filter.event_types.is_empty() || filter.event_types.contains(&event_type))
        && (filter.user_filters.is_empty()
            || filter
                .user_filters
                .iter()
                .any(|user| users.contains(&user.as_str())))
}

fn parse_id(value: &str) -> Result<Uuid, Status> {
    Uuid::parse_str(value).map_err(|_| Status::invalid_argument("the identifier is not a UUID"))
}

fn call_id(id: Option<common_pb::CallId>) -> Result<Uuid, Status> {
    let id = id.ok_or_else(|| Status::invalid_argument("call_id is required"))?;
    parse_id(&id.id)
}

fn paginate<T>(
    items: Vec<T>,
    page: Option<common_pb::PageRequest>,
) -> (Vec<T>, common_pb::PageInfo) {
    let page = page.unwrap_or_default();
    let defaults = PageRequest::default();
    let request = PageRequest {
        page: page.page.max(1),
        page_size: match page.page_size {
            0 => defaults.page_size,
            size => size.min(MAX_PAGE_SIZE),
        },
        ..defaults
    };
    let info = PageInfo::new(&request, items.len() as u64);
    let items = items
        .into_iter()
        .skip(request.offset() as usize)
        .take(request.limit() as usize)
        .collect();
    let info = common_pb::PageInfo {
        page: info.page,
        page_size: info.page_size,
        total_pages: info.total_pages,
        total_items: info.total_items,
        has_next: info.has_next,
        has_previous: info.has_previous,
    };
    (items, info)
}

fn invite_event(id: Uuid, event: pb::invite_event::Event) -> pb::InviteEvent {
    pb::InviteEvent {
        event: Some(event),
        call_id: Some(common_pb::CallId {
            id: id.to_string(),
            sip_call_id: id.to_string(),
            correlation_id: id.to_string(),
        }),
        timestamp: Some(timestamp(Utc::now())),
    }
}

fn uri_to_proto(address: SipAddress) -> common_pb::SipUri {
    common_pb::SipUri {
        user: address.user,
        domain: address.host,
        port: address.port.unwrap_or_default().into(),
        params: Default::default(),
    }
}

fn state_to_proto(state: CallState) -> pb::CallState {
    match state {
        CallState::Initiating => pb::CallState::StateInitiating,
        CallState::Ringing => pb::CallState::StateRinging,
        CallState::Answered => pb::CallState::StateAnswered,
        CallState::Held => pb::CallState::StateHeld,
        CallState::Terminated => pb::CallState::StateTerminated,
        CallState::Failed => pb::CallState::StateFailed,
    }
}

fn codecs(name: Option<String>) -> Vec<common_pb::Codec> {
    name.map(|name| common_pb::Codec {
        name,
        ..Default::default()
    })
    .into_iter()
    .collect()
}

fn quality_to_proto(quality: SessionQuality) -> common_pb::QosMetrics {
    common_pb::QosMetrics {
        jitter_ms: quality.jitter_ms(),
        packet_loss_percent: quality.packet_loss_percent(),
        rtt_ms: 0.0,
        mos: quality.mos().unwrap_or_default(),
        packets_sent: quality.caller.packets_sent + quality.callee.packets_sent,
        packets_received: quality.caller.packets_received + quality.callee.packets_received,
        bytes_sent: 0,
        bytes_received: 0,
    }
}

fn call_to_proto(call: CallInfo) -> pb::Call {
    let duration = call.answered_at.map(|answered_at| {
        let elapsed = call.ended_at.unwrap_or_else(Utc::now) - answered_at;
        prost_types::Duration {
            seconds: elapsed.num_seconds(),
            nanos: elapsed.subsec_nanos(),
        }
    });
    pb::Call {
        call_id: Some(common_pb::CallId {
            id: call.id.to_string(),
            sip_call_id: call.sip_call_id,
            correlation_id: call.id.to_string(),
        }),
        from: Some(uri_to_proto(call.caller)),
        to: Some(uri_to_proto(call.callee)),
        state: state_to_proto(call.state).into(),
        direction: match call.direction {
            CallDirection::Inbound => pb::CallDirection::DirectionInbound,
            CallDirection::Outbound => pb::CallDirection::DirectionOutbound,
        }
        .into(),
        started_at: Some(timestamp(call.started_at)),
        answered_at: call.answered_at.map(timestamp),
        duration,
        codecs: codecs(call.codec),
        qos: call.quality.map(quality_to_proto),
    }
}

fn registration_to_proto(binding: Binding, engine: &CallEngine) -> pb::Registration {
    pb::Registration {
        id: binding.id.to_string(),
        uri: Some(uri_to_proto(engine.address_of(&binding.user))),
        contact: binding.contact,
        registered_at: Some(timestamp(binding.registered_at)),
        expires_at: Some(timestamp(binding.expires_at)),
        user_agent: binding.user_agent.unwrap_or_default(),
        source_ip: binding.source.ip().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_bounded() {
        let page = |page, page_size| {
            Some(common_pb::PageRequest {
                page,
                page_size,
                ..Default::default()
            })
        };
        let items: Vec<u32> = (0..500).collect();

        let (first, info) = paginate(items.clone(), None);
        assert_eq!(first.len(), 20);
        assert_eq!(info.total_items, 500);
        assert!(info.has_next && !info.has_previous);

        let (all, _) = paginate(items.clone(), page(1, u32::MAX));
        assert_eq!(all.len(), MAX_PAGE_SIZE as usize);

        let (last, info) = paginate(items.clone(), page(5, 100));
        assert_eq!(last, (400..500).collect::<Vec<_>>());
        assert!(!info.has_next);

        assert!(paginate(items, page(u32::MAX, 200)).0.is_empty());
    }
}
