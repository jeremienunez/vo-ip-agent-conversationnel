use std::time::Duration;

use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Endpoint};
use tonic::Status;
use uuid::Uuid;

use voip_common::paging::PageRequest;
use voip_common::proto::common::{self as common_pb, CallId, SipUri};
use voip_common::proto::sip as pb;
use voip_common::proto::sip::sip_service_client::SipServiceClient;
use voip_common::service_token::SendToken;
use voip_common::{Result, ServiceToken, VoipError};

const TIMEOUT: Duration = Duration::from_secs(5);

type Answer<T> = std::result::Result<T, Status>;

/// Client of the signalling service, which holds the live calls.
#[derive(Clone)]
pub struct Signalling {
    client: SipServiceClient<InterceptedService<Channel, SendToken>>,
}

impl Signalling {
    /// The connection is opened on first use, and again as needed.
    pub fn new(url: &str, token: Option<ServiceToken>) -> Result<Self> {
        let channel = Endpoint::from_shared(url.to_string())
            .map_err(|e| VoipError::Config(format!("SIGNALLING_GRPC_URL is invalid: {e}")))?
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT)
            .connect_lazy();
        Ok(Self {
            client: SipServiceClient::with_interceptor(channel, SendToken(token)),
        })
    }

    pub async fn stats(&self) -> Answer<pb::GetStatsResponse> {
        let request = pb::GetStatsRequest {};
        Ok(self.client.clone().get_stats(request).await?.into_inner())
    }

    /// Ring `from`, then `to`, and connect them. Returns the identifier of the
    /// call, without waiting for the answers.
    pub async fn call(&self, from: String, to: String) -> Answer<String> {
        let request = pb::InviteRequest {
            from: subscriber(from),
            to: subscriber(to),
            ..Default::default()
        };
        let mut progress = self.client.clone().invite(request).await?.into_inner();
        let first = progress.message().await?;
        first
            .and_then(|event| event.call_id)
            .map(|id| id.id)
            .ok_or_else(|| Status::internal("the call has no identifier"))
    }

    pub async fn live_call(&self, id: Uuid) -> Answer<pb::Call> {
        let request = pb::GetCallRequest {
            call_id: call_id(id),
        };
        Ok(self.client.clone().get_call(request).await?.into_inner())
    }

    /// Live calls of `user`, or of everyone.
    pub async fn live_calls(
        &self,
        page: &PageRequest,
        user: Option<String>,
    ) -> Answer<pb::ListCallsResponse> {
        let request = pb::ListCallsRequest {
            page: page_of(page),
            filter_user: user.unwrap_or_default(),
            ..Default::default()
        };
        Ok(self.client.clone().list_calls(request).await?.into_inner())
    }

    pub async fn hang_up(&self, id: Uuid, reason: &str) -> Answer<()> {
        let request = pb::ByeRequest {
            call_id: call_id(id),
            reason: reason.into(),
        };
        self.client.clone().bye(request).await.map(|_| ())
    }

    /// Give the place of `by`, or of the callee, to `to`.
    pub async fn transfer(&self, id: Uuid, by: Option<String>, to: String) -> Answer<()> {
        let request = pb::TransferRequest {
            call_id: call_id(id),
            transfer_to: subscriber(to),
            transferred_by: by.unwrap_or_default(),
            ..Default::default()
        };
        self.client.clone().transfer(request).await.map(|_| ())
    }

    pub async fn registrations(&self, page: &PageRequest) -> Answer<pb::ListRegistrationsResponse> {
        let request = pb::ListRegistrationsRequest {
            page: page_of(page),
            ..Default::default()
        };
        let answer = self.client.clone().list_registrations(request).await?;
        Ok(answer.into_inner())
    }
}

fn subscriber(user: String) -> Option<SipUri> {
    Some(SipUri {
        user,
        ..Default::default()
    })
}

fn call_id(id: Uuid) -> Option<CallId> {
    Some(CallId {
        id: id.to_string(),
        ..Default::default()
    })
}

fn page_of(page: &PageRequest) -> Option<common_pb::PageRequest> {
    Some(common_pb::PageRequest {
        page: page.page,
        page_size: page.page_size,
        ..Default::default()
    })
}
