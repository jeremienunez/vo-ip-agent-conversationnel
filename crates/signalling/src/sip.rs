//! Entry point of the SIP messages: authenticates them, answers REGISTER, and
//! hands the calls over to the engine.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use rvoip_sip::api::AuthScheme;
use rvoip_sip::{
    CallHandler, CallHandlerDecision, Event, HeaderName, IncomingCall, IncomingRegister,
    SipAuthChallenge, SipAuthDecision, SipAuthScheme, SipAuthService, SipRequestOptions,
    SipTransportSecurityContext, TypedHeader,
};
use tracing::{debug, info, warn};

use voip_common::proto::common::EventType;
use voip_common::Metrics;

use crate::accounts::Accounts;
use crate::attempts::{AttemptLimiter, LimitedAuth, Verdict};
use crate::calls::{Calls, Notice};
use crate::config::SipConfig;
use crate::engine::{reason_phrase, CallEngine};
use crate::legs::{LegRouter, LegSignal};
use crate::location::{reachable_uri, LocationService, Registration};
use crate::uri::SipAddress;

/// Reacts to the SIP stack. Handlers run on a small pool of slots shared by
/// the whole server, so none of them may wait for a phone.
pub struct SipFrontend {
    config: SipConfig,
    auth: LimitedAuth,
    location: Arc<LocationService>,
    calls: Arc<Calls>,
    legs: Arc<LegRouter>,
    /// The engine needs the stack, which needs this handler: it is set right
    /// after the stack is created, before any message is delivered.
    engine: Arc<OnceLock<Arc<CallEngine>>>,
    registrations: prometheus::CounterVec,
}

/// What to do with a request that asks for a subscriber's identity.
enum Identity {
    User(String),
    Challenge(SipAuthChallenge),
    /// Too many wrong passwords.
    Blocked {
        retry_after: Duration,
    },
    Unavailable,
}

impl SipFrontend {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: SipConfig,
        accounts: Arc<Accounts>,
        attempts: Arc<AttemptLimiter>,
        location: Arc<LocationService>,
        calls: Arc<Calls>,
        legs: Arc<LegRouter>,
        engine: Arc<OnceLock<Arc<CallEngine>>>,
        metrics: &Metrics,
    ) -> Self {
        Self {
            auth: LimitedAuth {
                service: SipAuthService::new()
                    .with_digest_provider(config.domain.clone(), accounts),
                limiter: attempts,
            },
            config,
            location,
            calls,
            legs,
            engine,
            registrations: metrics.register_counter_vec(
                "voip_registration_total",
                "REGISTER requests by result (authentication challenges excluded)",
                &["result"],
            ),
        }
    }

    async fn register(&self, request: &IncomingRegister) -> rvoip_sip::Result<&'static str> {
        let user = match identity(request.authenticate_with(&self.auth).await) {
            Identity::User(user) => user,
            Identity::Challenge(challenge) => {
                request
                    .challenge_builder(AuthScheme::Digest)
                    .with_raw_www_authenticate(challenge.value)
                    .send()
                    .await?;
                // The first REGISTER of a phone never carries credentials.
                return Ok(if request.authorization.is_some() {
                    "unauthorized"
                } else {
                    "challenged"
                });
            }
            Identity::Blocked { retry_after } => {
                let seconds = u32::try_from(retry_after.as_secs())
                    .unwrap_or(u32::MAX)
                    .max(1);
                request
                    .reject_builder(503)
                    .with_raw_header(HeaderName::RetryAfter, seconds.to_string())?
                    .send()
                    .await?;
                return Ok("blocked");
            }
            Identity::Unavailable => {
                request.reject_builder(503).send().await?;
                return Ok("error");
            }
        };

        // A subscriber may only register phones for their own address.
        let Some(address) = SipAddress::parse(&request.to_uri) else {
            request.reject_builder(400).send().await?;
            return Ok("invalid");
        };
        if !self.config.is_local_host(&address.host) {
            request.reject_builder(404).send().await?;
            return Ok("invalid");
        }
        if address.user != user {
            warn!(
                user,
                target = address.user,
                "registration for someone else refused"
            );
            request.reject_builder(403).send().await?;
            return Ok("forbidden");
        }

        match requested_binding(request) {
            Contact::Missing => {
                // Query of the current bindings (RFC 3261 §10.2.3).
                let mut response = request.accept_builder();
                if let Some(binding) = self.location.lookup(&user).first() {
                    let left = (binding.expires_at - chrono::Utc::now()).num_seconds();
                    response = response
                        .with_contact_from_binding(binding.contact.clone())
                        .with_expires(left.clamp(0, i64::from(u32::MAX)) as u32);
                }
                response.send().await?;
                Ok("query")
            }
            Contact::All if request.expires == 0 => {
                self.location.unregister_all(&user);
                request.accept_builder().with_expires(0).send().await?;
                Ok("unregistered")
            }
            Contact::All | Contact::Invalid => {
                request.reject_builder(400).send().await?;
                Ok("invalid")
            }
            Contact::Phone {
                contact,
                expires: 0,
            } => {
                self.location.unregister(&user, &contact.to_string());
                request.accept_builder().with_expires(0).send().await?;
                info!(user, "phone unregistered");
                Ok("unregistered")
            }
            Contact::Phone { expires, .. } if expires < SipConfig::MIN_EXPIRES => {
                request
                    .reject_builder(423)
                    .with_min_expires(SipConfig::MIN_EXPIRES)
                    .send()
                    .await?;
                Ok("too_brief")
            }
            Contact::Phone { contact, expires } => {
                let transport = request.transport_security_context();
                let Some(source) = source_address(transport) else {
                    warn!("REGISTER without source address refused");
                    request.reject_builder(500).send().await?;
                    return Ok("error");
                };
                let expires = expires.min(self.config.max_expires);
                let binding = self.location.register(
                    &user,
                    Registration {
                        contact: contact.to_string(),
                        target: reachable_uri(&contact, source, transport.transport.as_deref()),
                        source,
                        user_agent: user_agent(request),
                        expires,
                    },
                );
                request
                    .accept_builder()
                    .with_expires(expires)
                    .with_contact_from_binding(binding.contact.clone())
                    .send()
                    .await?;
                info!(user, target = binding.target, expires, "phone registered");
                self.calls.announce(Notice::Registration(
                    EventType::RegistrationSuccess,
                    binding,
                ));
                Ok("success")
            }
        }
    }

    /// Decide what to do with an INVITE. `Err` is the status to refuse it with.
    async fn admit(&self, call: &IncomingCall) -> Result<(SipAddress, SipAddress), u16> {
        let engine = self.engine.get().ok_or(503_u16)?;
        if engine.is_closing() {
            return Err(503);
        }
        let user = match identity(call.authenticate_with(&self.auth).await) {
            Identity::User(user) => user,
            Identity::Challenge(challenge) => {
                if let Err(error) = call
                    .challenge_builder(AuthScheme::Digest)
                    .with_auth_challenge(&challenge)
                    .send()
                    .await
                {
                    debug!(%error, "challenge not sent");
                }
                return Err(401);
            }
            Identity::Blocked { .. } | Identity::Unavailable => return Err(503),
        };
        // The callee trusts the displayed caller: it must be the real one.
        let from = SipAddress::parse(&call.from).ok_or(403_u16)?;
        if from.user != user {
            warn!(
                user,
                claimed = from.user,
                "call under another identity refused"
            );
            return Err(403);
        }
        let target = call
            .raw_request()
            .map_or_else(|| call.to.clone(), |request| request.uri().to_string());
        let callee = SipAddress::parse(&target).ok_or(404_u16)?;
        let callee = if self.config.is_local_host(&callee.host) {
            engine.address_of(&callee.user)
        } else {
            callee
        };
        Ok((engine.address_of(&user), callee))
    }
}

#[async_trait]
impl CallHandler for SipFrontend {
    async fn on_event(&self, event: Event) {
        if let Some((leg, signal)) = LegSignal::from_event(&event) {
            self.legs.dispatch(leg, signal);
        }
    }

    async fn on_incoming_call(&self, call: IncomingCall) -> CallHandlerDecision {
        let (caller, callee) = match self.admit(&call).await {
            Ok(parties) => parties,
            // After a challenge the INVITE is already answered: the stack
            // ignores this decision.
            Err(status) => {
                return CallHandlerDecision::Reject {
                    status,
                    reason: reason_phrase(status).to_string(),
                }
            }
        };
        let Some(engine) = self.engine.get() else {
            return CallHandlerDecision::Reject {
                status: 503,
                reason: reason_phrase(503).to_string(),
            };
        };
        let sip_call_id = call
            .raw_request()
            .and_then(|request| request.call_id().map(|id| id.value().to_string()))
            .unwrap_or_default();
        engine.connect(call.call_id.clone(), sip_call_id, caller, callee);
        // The engine answers the INVITE. The deadline only matters if its task
        // disappeared: the stack then refuses the call by itself.
        CallHandlerDecision::Defer(call.defer(engine.answer_deadline()))
    }

    async fn on_register_received(&self, register: IncomingRegister) {
        match self.register(&register).await {
            Ok("challenged") => {}
            Ok(result) => self.registrations.with_label_values(&[result]).inc(),
            Err(error) => {
                self.registrations.with_label_values(&["error"]).inc();
                warn!(%error, "REGISTER could not be answered");
            }
        }
    }
}

fn identity(verdict: rvoip_sip::Result<Verdict>) -> Identity {
    match verdict {
        Ok(Verdict::Blocked { retry_after }) => Identity::Blocked { retry_after },
        Ok(Verdict::Checked(SipAuthDecision::Authorized(identity))) => match identity.username {
            Some(user) => Identity::User(user),
            None => Identity::Unavailable,
        },
        Ok(Verdict::Checked(SipAuthDecision::Rejected { challenges })) => challenges
            .into_iter()
            .find(|challenge| challenge.scheme == SipAuthScheme::Digest)
            .map_or(Identity::Unavailable, Identity::Challenge),
        Err(error) => {
            warn!(%error, "authentication could not be evaluated");
            Identity::Unavailable
        }
    }
}

enum Contact {
    Missing,
    /// `Contact: *`
    All,
    Phone {
        contact: SipAddress,
        expires: u32,
    },
    Invalid,
}

/// Read the binding from the original request: the summary built by the stack
/// ignores `Contact: *`, a missing Contact, and the `expires` parameter.
fn requested_binding(request: &IncomingRegister) -> Contact {
    let Some(raw) = request.raw_request() else {
        return Contact::Invalid;
    };
    let contact = raw.headers.iter().find_map(|header| match header {
        TypedHeader::Contact(contact) => Some(contact),
        _ => None,
    });
    let Some(contact) = contact else {
        return Contact::Missing;
    };
    if contact.is_star() {
        return Contact::All;
    }
    let Some(address) = contact.address() else {
        return Contact::Invalid;
    };
    match SipAddress::parse(&address.uri.to_string()) {
        Some(phone) => Contact::Phone {
            contact: phone,
            expires: contact.expires().unwrap_or(request.expires),
        },
        None => Contact::Invalid,
    }
}

fn user_agent(request: &IncomingRegister) -> Option<String> {
    request
        .raw_request()?
        .headers
        .iter()
        .find_map(|header| match header {
            TypedHeader::UserAgent(products) => {
                Some(products.join(" ").chars().take(128).collect())
            }
            _ => None,
        })
}

pub fn source_address(transport: &SipTransportSecurityContext) -> Option<SocketAddr> {
    transport.remote_addr.as_deref()?.parse().ok()
}
