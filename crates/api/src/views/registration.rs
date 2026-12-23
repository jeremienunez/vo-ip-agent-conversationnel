use serde::Serialize;

use voip_common::proto::sip as pb;

use super::date;

/// A phone that can be called.
#[derive(Debug, Serialize)]
pub struct RegistrationView {
    id: String,
    user: String,
    contact: String,
    source_ip: String,
    user_agent: Option<String>,
    registered_at: Option<String>,
    expires_at: Option<String>,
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
