use tonic::{Request, Response, Status};
use uuid::Uuid;

use voip_common::proto::common as common_pb;
use voip_common::proto::sip as pb;
use voip_common::proto::sip::sip_service_server::SipService;
use voip_common::storage::validate_sip_username;
use voip_common::VoipError;
use voip_core::domain::{Address, Call};

use super::follow::{self, EventStream};
use super::paging::paginate;
use super::{convert, ControlApi};
use crate::adapters::observers::timestamp;

#[tonic::async_trait]
impl SipService for ControlApi {
    type InviteStream = EventStream<pb::InviteEvent>;
    type SubscribeStream = EventStream<pb::SipEvent>;

    // ----- Calls -----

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
        // Listen first, so that no event of the call can be missed.
        let notices = self.notices.subscribe();
        let placed = self.calls.place(caller, callee).await;
        let id = placed.map_err(convert::error)?;
        Ok(Response::new(follow::call_progress(id, notices)))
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

    /// Give the place of a party to someone else. The call keeps its
    /// identifier; its events tell when the new person answers.
    async fn transfer(
        &self,
        request: Request<pb::TransferRequest>,
    ) -> Result<Response<pb::TransferResponse>, Status> {
        let request = request.into_inner();
        if request.attended {
            return Err(Status::unimplemented(
                "attended transfers are made by the phones",
            ));
        }
        let id = call_id(request.call_id)?;
        let to = self.subscriber("transfer_to", request.transfer_to)?;
        let by = Some(request.transferred_by).filter(|user| !user.is_empty());
        let transfer = self.calls.transfer(id, by.as_deref(), to).await;
        transfer.map_err(convert::error)?;
        Ok(Response::new(pb::TransferResponse {
            success: true,
            new_call_id: id.to_string(),
            error: None,
        }))
    }

    async fn list_calls(
        &self,
        request: Request<pb::ListCallsRequest>,
    ) -> Result<Response<pb::ListCallsResponse>, Status> {
        let request = request.into_inner();
        let mut calls = self.registry.list();
        if request.filter_state() != pb::CallState::StateUnknown {
            calls.retain(|call| convert::state(call.state) == request.filter_state());
        }
        if !request.filter_user.is_empty() {
            calls.retain(|call| follow::parties(call).contains(&request.filter_user.as_str()));
        }
        let (calls, page_info) = paginate(calls, request.page);
        Ok(Response::new(pb::ListCallsResponse {
            calls: calls.into_iter().map(|call| self.live_call(call)).collect(),
            page_info: Some(page_info),
        }))
    }

    async fn get_call(
        &self,
        request: Request<pb::GetCallRequest>,
    ) -> Result<Response<pb::Call>, Status> {
        let id = call_id(request.into_inner().call_id)?;
        let call = self.registry.get(id);
        let call = call.ok_or_else(|| Status::not_found(format!("call {id}")))?;
        Ok(Response::new(self.live_call(call)))
    }

    // ----- Registrations -----

    async fn list_registrations(
        &self,
        request: Request<pb::ListRegistrationsRequest>,
    ) -> Result<Response<pb::ListRegistrationsResponse>, Status> {
        let request = request.into_inner();
        let mut phones = self.phones.all();
        if !request.filter_user.is_empty() {
            phones.retain(|phone| phone.user == request.filter_user);
        }
        let (phones, page_info) = paginate(phones, request.page);
        let registration = |phone| convert::registration(phone, &self.home);
        Ok(Response::new(pb::ListRegistrationsResponse {
            registrations: phones.into_iter().map(registration).collect(),
            page_info: Some(page_info),
        }))
    }

    async fn unregister(
        &self,
        request: Request<pb::UnregisterRequest>,
    ) -> Result<Response<pb::UnregisterResponse>, Status> {
        let id = parse_id(&request.into_inner().registration_id)?;
        self.phones
            .unregister_id(id)
            .ok_or_else(|| Status::not_found(format!("registration {id}")))?;
        Ok(Response::new(pb::UnregisterResponse {
            success: true,
            error: None,
        }))
    }

    // ----- Supervision -----

    async fn get_stats(
        &self,
        _: Request<pb::GetStatsRequest>,
    ) -> Result<Response<pb::GetStatsResponse>, Status> {
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Ok(Response::new(pb::GetStatsResponse {
            active_calls: count(self.registry.len()),
            registrations: count(self.phones.all().len()),
            media_sessions: count(self.calls.conversations()),
            started_at: Some(timestamp(self.started_at)),
        }))
    }

    async fn subscribe(
        &self,
        request: Request<pb::SubscribeRequest>,
    ) -> Result<Response<Self::SubscribeStream>, Status> {
        Ok(Response::new(follow::events(
            self.notices.subscribe(),
            request.into_inner().filters,
            self.service_name.clone(),
            self.home.clone(),
        )))
    }

    // ----- Left to the phones -----

    async fn register(
        &self,
        _: Request<pb::RegisterRequest>,
    ) -> Result<Response<pb::RegisterResponse>, Status> {
        Err(Status::unimplemented("phones register over SIP"))
    }

    async fn answer(
        &self,
        _: Request<pb::AnswerRequest>,
    ) -> Result<Response<pb::AnswerResponse>, Status> {
        Err(Status::unimplemented("calls are answered by the phones"))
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
}

impl ControlApi {
    /// Address of a subscriber named in a request. Without domain, it is one
    /// of ours.
    fn subscriber(
        &self,
        field: &str,
        uri: Option<common_pb::SipUri>,
    ) -> Result<Address, VoipError> {
        let uri = uri.ok_or_else(|| VoipError::Validation(format!("{field} is required")))?;
        validate_sip_username(&uri.user)
            .map_err(|error| VoipError::Validation(format!("{field}: {error}")))?;
        if uri.domain.is_empty() {
            Ok(self.home.address_of(&uri.user))
        } else {
            Ok(self.home.canonical(Address::new(uri.user, uri.domain)))
        }
    }

    fn end_call(&self, id: Option<common_pb::CallId>, reason: &str) -> Result<(), VoipError> {
        let reason = match reason {
            "" => "requested by the API",
            reason => reason,
        };
        self.calls.end(call_id(id)?, reason).map_err(convert::error)
    }

    /// Complete a live call with what changes at every moment.
    fn live_call(&self, mut call: Call) -> pb::Call {
        let id = call.id;
        call.quality = call.quality.or_else(|| self.calls.quality(id));
        pb::Call {
            on_line: self.calls.users_on_line(id),
            ..convert::call(call)
        }
    }
}

fn parse_id(value: &str) -> Result<Uuid, VoipError> {
    Uuid::parse_str(value).map_err(|_| VoipError::Validation("the identifier is not a UUID".into()))
}

fn call_id(id: Option<common_pb::CallId>) -> Result<Uuid, VoipError> {
    let id = id.ok_or_else(|| VoipError::Validation("call_id is required".into()))?;
    parse_id(&id.id)
}
