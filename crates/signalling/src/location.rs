//! Location service (RFC 3261 §10): which phones each subscriber is using.

use std::net::{IpAddr, SocketAddr};

use chrono::{DateTime, TimeDelta, Utc};
use dashmap::DashMap;
use uuid::Uuid;

use crate::uri::SipAddress;

/// A subscriber rarely has more phones than this; the bound keeps one account
/// from making every call to it fork without limit.
const MAX_BINDINGS: usize = 10;

/// One registered phone.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub id: Uuid,
    pub user: String,
    /// Contact exactly as the phone registered it.
    pub contact: String,
    /// URI to call to reach the phone, see [`reachable_uri`].
    pub target: String,
    pub source: SocketAddr,
    pub user_agent: Option<String>,
    pub registered_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// What a phone asks for in a REGISTER.
#[derive(Debug, Clone)]
pub struct Registration {
    pub contact: String,
    pub target: String,
    pub source: SocketAddr,
    pub user_agent: Option<String>,
    pub expires: u32,
}

/// In-memory registry of the phones.
#[derive(Debug, Default)]
pub struct LocationService {
    bindings: DashMap<String, Vec<Binding>>,
}

impl LocationService {
    /// Add or refresh a phone of `user`. The oldest binding leaves when the
    /// subscriber has too many.
    pub fn register(&self, user: &str, request: Registration) -> Binding {
        let now = Utc::now();
        let mut bindings = self.bindings.entry(user.to_string()).or_default();
        bindings.retain(|b| b.expires_at > now);

        let existing = bindings.iter().position(|b| b.contact == request.contact);
        let (id, registered_at) = match existing {
            Some(index) => {
                let previous = bindings.remove(index);
                (previous.id, previous.registered_at)
            }
            None => (Uuid::new_v4(), now),
        };
        let binding = Binding {
            id,
            user: user.to_string(),
            contact: request.contact,
            target: request.target,
            source: request.source,
            user_agent: request.user_agent,
            registered_at,
            expires_at: now + TimeDelta::seconds(i64::from(request.expires)),
        };
        bindings.push(binding.clone());
        if bindings.len() > MAX_BINDINGS {
            bindings.remove(0);
        }
        binding
    }

    /// Remove the phone of `user` registered with `contact`.
    pub fn unregister(&self, user: &str, contact: &str) -> Option<Binding> {
        self.remove(user, |b| b.contact == contact).pop()
    }

    /// Remove every phone of `user`.
    pub fn unregister_all(&self, user: &str) -> Vec<Binding> {
        self.remove(user, |_| true)
    }

    /// Remove a phone by registration identifier.
    pub fn unregister_id(&self, id: Uuid) -> Option<Binding> {
        let user = self
            .bindings
            .iter()
            .find(|entry| entry.value().iter().any(|b| b.id == id))
            .map(|entry| entry.key().clone())?;
        self.remove(&user, |b| b.id == id).pop()
    }

    /// Phones on which `user` can be called, most recently refreshed first.
    pub fn lookup(&self, user: &str) -> Vec<Binding> {
        let now = Utc::now();
        self.bindings
            .get(user)
            .map(|bindings| {
                bindings
                    .iter()
                    .rev()
                    .filter(|b| b.expires_at > now)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every valid registration, ordered by user.
    pub fn all(&self) -> Vec<Binding> {
        let now = Utc::now();
        let mut all: Vec<Binding> = self
            .bindings
            .iter()
            .flat_map(|entry| entry.value().clone())
            .filter(|b| b.expires_at > now)
            .collect();
        all.sort_by(|a, b| (&a.user, a.registered_at).cmp(&(&b.user, b.registered_at)));
        all
    }

    /// Drop and return the registrations that were not refreshed in time.
    pub fn purge_expired(&self) -> Vec<Binding> {
        let now = Utc::now();
        let users: Vec<String> = self.bindings.iter().map(|e| e.key().clone()).collect();
        users
            .iter()
            .flat_map(|user| self.remove(user, |b| b.expires_at <= now))
            .collect()
    }

    fn remove(&self, user: &str, matches: impl Fn(&Binding) -> bool) -> Vec<Binding> {
        let mut removed = Vec::new();
        if let Some(mut bindings) = self.bindings.get_mut(user) {
            bindings.retain(|b| {
                let remove = matches(b);
                if remove {
                    removed.push(b.clone());
                }
                !remove
            });
        }
        self.bindings
            .remove_if(user, |_, bindings| bindings.is_empty());
        removed
    }
}

/// URI at which a phone that registered `contact` from `source` is reachable.
///
/// The Contact is used as is when it names the address the request came from.
/// Otherwise the phone is behind a NAT, or announced a name that means nothing
/// here, and only the source address can work. Calls are therefore never sent
/// to a host other than the one that registered.
pub fn reachable_uri(contact: &SipAddress, source: SocketAddr, transport: Option<&str>) -> String {
    let same_host = contact
        .host
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip == source.ip());
    let address = if same_host {
        contact.clone()
    } else {
        SipAddress {
            user: contact.user.clone(),
            host: source.ip().to_string(),
            port: Some(source.port()),
        }
    };
    match transport {
        Some(transport) if !transport.eq_ignore_ascii_case("udp") => {
            format!("{address};transport={}", transport.to_ascii_lowercase())
        }
        _ => address.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(contact: &str, expires: u32) -> Registration {
        Registration {
            contact: contact.into(),
            target: contact.into(),
            source: "192.0.2.1:5060".parse().unwrap(),
            user_agent: None,
            expires,
        }
    }

    #[test]
    fn refreshing_keeps_the_identity_of_the_binding() {
        let location = LocationService::default();
        let first = location.register("alice", request("sip:alice@a", 60));
        let second = location.register("alice", request("sip:alice@a", 600));
        assert_eq!(first.id, second.id);
        assert_eq!(first.registered_at, second.registered_at);
        assert!(second.expires_at > first.expires_at);
        assert_eq!(location.lookup("alice").len(), 1);
    }

    #[test]
    fn phones_are_removed_one_by_one_or_all_together() {
        let location = LocationService::default();
        location.register("alice", request("sip:alice@a", 60));
        location.register("alice", request("sip:alice@b", 60));
        let c = location.register("alice", request("sip:alice@c", 60));

        assert!(location.unregister("alice", "sip:alice@a").is_some());
        assert!(location.unregister("alice", "sip:alice@a").is_none());
        assert_eq!(location.unregister_id(c.id).unwrap().id, c.id);
        assert_eq!(location.unregister_all("alice").len(), 1);
        assert!(location.lookup("alice").is_empty());
        assert!(location.bindings.is_empty());
    }

    #[test]
    fn expired_phones_are_not_called() {
        let location = LocationService::default();
        location.register("alice", request("sip:alice@a", 0));
        assert!(location.lookup("alice").is_empty());
        assert!(location.all().is_empty());
        assert_eq!(location.purge_expired().len(), 1);
        assert!(location.purge_expired().is_empty());
    }

    #[test]
    fn the_oldest_phone_leaves_when_there_are_too_many() {
        let location = LocationService::default();
        for index in 0..=MAX_BINDINGS {
            location.register("alice", request(&format!("sip:alice@h{index}"), 60));
        }
        let contacts: Vec<_> = location
            .lookup("alice")
            .into_iter()
            .map(|b| b.contact)
            .collect();
        assert_eq!(contacts.len(), MAX_BINDINGS);
        assert_eq!(contacts[0], format!("sip:alice@h{MAX_BINDINGS}"));
        assert!(!contacts.contains(&"sip:alice@h0".to_string()));
    }

    #[test]
    fn nated_contacts_are_replaced_by_the_source_address() {
        let source = "203.0.113.7:40001".parse().unwrap();
        let uri = |contact: &str, transport| {
            reachable_uri(&SipAddress::parse(contact).unwrap(), source, transport)
        };
        assert_eq!(
            uri("sip:a@203.0.113.7:5060", Some("UDP")),
            "sip:a@203.0.113.7:5060"
        );
        assert_eq!(
            uri("sip:a@192.168.1.5:5060", None),
            "sip:a@203.0.113.7:40001"
        );
        assert_eq!(
            uri("sip:a@phone.invalid", Some("TCP")),
            "sip:a@203.0.113.7:40001;transport=tcp"
        );
    }
}
