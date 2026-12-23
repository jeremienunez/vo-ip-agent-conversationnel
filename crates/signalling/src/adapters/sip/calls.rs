use std::sync::Arc;

use tracing::warn;

use voip_core::domain::{Address, HomeDomain};
use voip_core::ports::LineId;
use voip_core::usecases::calls::{CallService, IncomingCall};
use voip_sip::message::headers;
use voip_sip::{CallLeg, Protocol, Request, StatusCode};

use super::address::subscriber;
use super::identity::{seconds, Identity, IdentityCheck};

/// Checks the calls that arrive, and hands them over to the call service.
pub struct CallDesk {
    pub identity: Arc<IdentityCheck>,
    pub calls: Arc<CallService>,
    pub home: HomeDomain,
}

/// Refusal, with a header that explains it.
type Refusal = (StatusCode, Option<(&'static str, String)>);

impl CallDesk {
    pub async fn receive(&self, leg: &CallLeg) {
        // The caller may already have given up.
        let Some(invite) = leg.invite() else {
            return;
        };
        match self.admit(&invite, leg).await {
            Ok((caller, callee)) => {
                self.calls.receive(IncomingCall {
                    line: LineId(leg.id().to_string()),
                    sip_call_id: invite.call_id().to_string(),
                    caller,
                    callee,
                    phone_ip: leg.peer().address.ip(),
                    private: leg.peer().protocol == Protocol::Tls,
                    sdp: invite.sdp(),
                });
            }
            Err((status, header)) => leg.reject_with(status, header).await,
        }
    }

    /// Who calls whom.
    async fn admit(&self, invite: &Request, leg: &CallLeg) -> Result<(Address, Address), Refusal> {
        if self.calls.is_closing() {
            return Err((StatusCode::SERVICE_UNAVAILABLE, None));
        }
        let user = match self.identity.check(invite, leg.peer()).await {
            Identity::Known(user) => user,
            Identity::Unproven { challenge } => {
                let header = (headers::WWW_AUTHENTICATE, challenge);
                return Err((StatusCode::UNAUTHORIZED, Some(header)));
            }
            Identity::Blocked { retry_after } => {
                let header = (headers::RETRY_AFTER, seconds(retry_after).to_string());
                return Err((StatusCode::SERVICE_UNAVAILABLE, Some(header)));
            }
            Identity::Unavailable => return Err((StatusCode::SERVICE_UNAVAILABLE, None)),
        };
        // The callee trusts the displayed caller: it must be the real one.
        let from = invite.from().ok().and_then(|from| subscriber(&from.uri));
        if from.as_ref().is_none_or(|from| from.user != user) {
            warn!(user, claimed = ?from, "call under another identity refused");
            return Err((StatusCode::FORBIDDEN, None));
        }
        let callee = subscriber(&invite.uri).ok_or((StatusCode::NOT_FOUND, None))?;
        Ok((self.home.address_of(&user), self.home.canonical(callee)))
    }
}
