use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use tracing::{info, warn};

use voip_common::{Metrics, Result};
use voip_core::domain::{HomeDomain, Phone};
use voip_core::usecases::PhoneBook;
use voip_sip::message::{headers, NameAddr};
use voip_sip::transaction::ServerTransaction;
use voip_sip::{Request, Response, SipUri, StatusCode};

use super::address::{phone_contact, subscriber};
use super::identity::{seconds, Identity, IdentityCheck};
use crate::config::SipConfig;

/// Answers the REGISTER requests, by which a phone tells where it is.
pub struct Registrar {
    identity: Arc<IdentityCheck>,
    phones: Arc<PhoneBook>,
    home: HomeDomain,
    max_expires: u32,
    results: prometheus::CounterVec,
}

/// What the phone asks for.
enum Wish {
    /// Only the list of the registered phones (RFC 3261 §10.2.3).
    List,
    Forget(SipUri),
    /// `Contact: *`
    ForgetAll,
    Register {
        contact: SipUri,
        expires: u32,
    },
    Nonsense,
}

impl Registrar {
    pub fn new(
        identity: Arc<IdentityCheck>,
        phones: Arc<PhoneBook>,
        home: HomeDomain,
        max_expires: u32,
        metrics: &Metrics,
    ) -> Result<Self> {
        Ok(Self {
            identity,
            phones,
            home,
            max_expires,
            results: metrics.register_counter_vec(
                "voip_registration_total",
                "REGISTER requests by result (authentication challenges excluded)",
                &["result"],
            )?,
        })
    }

    pub async fn receive(&self, transaction: &Arc<ServerTransaction>) {
        let (response, result) = self.decide(transaction).await;
        if response.status.is_success() {
            transaction.respond(response).await;
        } else {
            transaction.dismiss(response).await;
        }
        if let Some(result) = result {
            self.results.with_label_values(&[result]).inc();
        }
    }

    /// Response to send, and its name in the metrics.
    async fn decide(&self, transaction: &ServerTransaction) -> (Response, Option<&'static str>) {
        let request = &transaction.request;
        let refuse = |status, result| (request.response(status), Some(result));
        let user = match self.identity.check(request, transaction.peer).await {
            Identity::Known(user) => user,
            Identity::Unproven { challenge } => {
                let response = request
                    .response(StatusCode::UNAUTHORIZED)
                    .with_header(headers::WWW_AUTHENTICATE, challenge);
                // The first request of a phone never carries a proof.
                let tried = request.headers.get(headers::AUTHORIZATION).is_some();
                return (response, tried.then_some("unauthorized"));
            }
            Identity::Blocked { retry_after } => {
                let response = request
                    .response(StatusCode::SERVICE_UNAVAILABLE)
                    .with_header(headers::RETRY_AFTER, seconds(retry_after));
                return (response, Some("blocked"));
            }
            Identity::Unavailable => return refuse(StatusCode::SERVICE_UNAVAILABLE, "error"),
        };
        transaction.welcome_sender();

        // A subscriber may only register phones for their own address.
        let Some(address) = request.to().ok().and_then(|to| subscriber(&to.uri)) else {
            return refuse(StatusCode::BAD_REQUEST, "invalid");
        };
        if !self.home.owns(&address.host) {
            return refuse(StatusCode::NOT_FOUND, "invalid");
        }
        if address.user != user {
            warn!(
                user,
                target = address.user,
                "registration for someone else refused"
            );
            return refuse(StatusCode::FORBIDDEN, "forbidden");
        }

        let result = match wish(request, self.max_expires) {
            Wish::List => "query",
            Wish::Forget(contact) => {
                self.phones.unregister(&user, &contact.to_string());
                info!(user, "phone unregistered");
                "unregistered"
            }
            Wish::ForgetAll => {
                self.phones.unregister_all(&user);
                info!(user, "all phones unregistered");
                "unregistered"
            }
            Wish::Register { expires, .. } if expires < SipConfig::MIN_EXPIRES => {
                let response = request
                    .response(StatusCode::INTERVAL_TOO_BRIEF)
                    .with_header(headers::MIN_EXPIRES, SipConfig::MIN_EXPIRES);
                return (response, Some("too_brief"));
            }
            Wish::Register { contact, expires } => {
                let agent = request.headers.get(headers::USER_AGENT);
                let agent = agent.map(|agent| agent.chars().take(128).collect());
                let contact = phone_contact(&contact, transaction.peer, agent);
                let lifetime = expires.min(self.max_expires);
                let lifetime = Duration::from_secs(u64::from(lifetime));
                self.phones.register(&user, contact, lifetime);
                "success"
            }
            Wish::Nonsense => return refuse(StatusCode::BAD_REQUEST, "invalid"),
        };
        let mut response = request.response(StatusCode::OK);
        for phone in self.phones.phones_of(&user) {
            response.headers.push(headers::CONTACT, described(&phone));
        }
        (response, Some(result))
    }
}

/// `<sip:alice@192.0.2.1:5060>;expires=3600`
fn described(phone: &Phone) -> String {
    let left = (phone.expires_at - OffsetDateTime::now_utc()).whole_milliseconds();
    // Rounded up: the phone must not believe that it was granted less.
    let left = left.max(0).unsigned_abs().div_ceil(1000);
    format!("<{}>;expires={left}", phone.contact.uri)
}

fn wish(request: &Request, default_expires: u32) -> Wish {
    let expires = request
        .headers
        .get(headers::EXPIRES)
        .and_then(|value| value.trim().parse::<u32>().ok());
    let Some(contact) = request.headers.get(headers::CONTACT) else {
        return Wish::List;
    };
    if contact.trim() == "*" {
        return match expires {
            Some(0) => Wish::ForgetAll,
            _ => Wish::Nonsense,
        };
    }
    let Ok(NameAddr { uri, params, .. }) = NameAddr::parse(contact) else {
        return Wish::Nonsense;
    };
    if uri.user.is_none() {
        return Wish::Nonsense;
    }
    let own = params.get("expires").and_then(|value| value.parse().ok());
    match own.or(expires).unwrap_or(default_expires) {
        0 => Wish::Forget(uri),
        expires => Wish::Register {
            contact: uri,
            expires,
        },
    }
}
