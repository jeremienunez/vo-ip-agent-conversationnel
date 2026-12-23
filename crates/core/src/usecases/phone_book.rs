//! Which phones each subscriber is using (the "location service" of RFC 3261,
//! section 10).

use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use time::OffsetDateTime;
use tracing::info;
use uuid::Uuid;

use crate::domain::{Phone, PhoneContact};
use crate::ports::{Notice, Observer, RegistrationEvent};

/// A subscriber rarely has more phones than this. The bound keeps one account
/// from making every call to it ring without limit.
const MAX_PHONES: usize = 10;

/// The registered phones, in memory: they register again after a restart.
pub struct PhoneBook {
    phones: DashMap<String, Vec<Phone>>,
    observer: Arc<dyn Observer>,
}

impl PhoneBook {
    pub fn new(observer: Arc<dyn Observer>) -> Self {
        Self {
            phones: DashMap::new(),
            observer,
        }
    }

    /// Add or refresh a phone of `user`. The oldest one leaves when the
    /// subscriber has too many.
    pub fn register(&self, user: &str, contact: PhoneContact, lifetime: Duration) -> Phone {
        let now = OffsetDateTime::now_utc();
        let phone = {
            let mut phones = self.phones.entry(user.to_string()).or_default();
            phones.retain(|phone| phone.expires_at > now);

            // A phone that restarts often changes its contact, but there is
            // only one phone at a given address.
            let known = phones
                .iter()
                .find(|phone| phone.contact.is_same_phone(&contact))
                .cloned();
            phones.retain(|phone| !phone.contact.is_same_phone(&contact));
            let phone = Phone {
                id: known.as_ref().map_or_else(Uuid::new_v4, |known| known.id),
                user: user.to_string(),
                contact,
                registered_at: known.map_or(now, |known| known.registered_at),
                expires_at: now + lifetime,
            };
            phones.push(phone.clone());
            if phones.len() > MAX_PHONES {
                phones.remove(0);
            }
            phone
        };
        info!(
            user,
            address = %phone.contact.address,
            transport = ?phone.contact.transport,
            lifetime_secs = lifetime.as_secs(),
            "phone registered"
        );
        self.tell(RegistrationEvent::Registered, &phone);
        phone
    }

    /// Remove the phone of `user` registered with `contact`.
    pub fn unregister(&self, user: &str, contact: &str) -> Option<Phone> {
        self.remove(user, |phone| phone.contact.uri == contact)
            .pop()
    }

    /// Remove every phone of `user`.
    pub fn unregister_all(&self, user: &str) -> Vec<Phone> {
        self.remove(user, |_| true)
    }

    /// Remove a phone by registration identifier.
    pub fn unregister_id(&self, id: Uuid) -> Option<Phone> {
        let user = self
            .phones
            .iter()
            .find(|entry| entry.value().iter().any(|phone| phone.id == id))
            .map(|entry| entry.key().clone())?;
        self.remove(&user, |phone| phone.id == id).pop()
    }

    /// Phones on which `user` can be called, most recently refreshed first.
    pub fn phones_of(&self, user: &str) -> Vec<Phone> {
        let now = OffsetDateTime::now_utc();
        self.phones
            .get(user)
            .map(|phones| {
                let valid = phones.iter().rev().filter(|phone| phone.expires_at > now);
                valid.cloned().collect()
            })
            .unwrap_or_default()
    }

    /// Every registered phone, ordered by user.
    pub fn all(&self) -> Vec<Phone> {
        let now = OffsetDateTime::now_utc();
        let mut all: Vec<Phone> = self
            .phones
            .iter()
            .flat_map(|entry| entry.value().clone())
            .filter(|phone| phone.expires_at > now)
            .collect();
        all.sort_by(|a, b| (&a.user, a.registered_at).cmp(&(&b.user, b.registered_at)));
        all
    }

    /// Forget the phones that did not register again in time.
    pub fn purge_expired(&self) {
        let now = OffsetDateTime::now_utc();
        let expired = |phone: &Phone| phone.expires_at <= now;
        let users: Vec<String> = self
            .phones
            .iter()
            .filter(|entry| entry.value().iter().any(expired))
            .map(|entry| entry.key().clone())
            .collect();
        for phone in users.iter().flat_map(|user| self.remove(user, expired)) {
            info!(user = phone.user, "registration expired");
            self.tell(RegistrationEvent::Expired, &phone);
        }
    }

    fn remove(&self, user: &str, matches: impl Fn(&Phone) -> bool) -> Vec<Phone> {
        let mut removed = Vec::new();
        if let Some(mut phones) = self.phones.get_mut(user) {
            phones.retain(|phone| {
                let leaves = matches(phone);
                if leaves {
                    removed.push(phone.clone());
                }
                !leaves
            });
        }
        self.phones.remove_if(user, |_, phones| phones.is_empty());
        removed
    }

    fn tell(&self, event: RegistrationEvent, phone: &Phone) {
        self.observer
            .notify(&Notice::Registration(event, phone.clone()));
    }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;

    use super::*;
    use crate::domain::Transport;

    const MINUTE: Duration = Duration::from_secs(60);

    #[derive(Default)]
    struct Journal(Mutex<Vec<RegistrationEvent>>);

    impl Observer for Journal {
        fn notify(&self, notice: &Notice) {
            if let Notice::Registration(event, _) = notice {
                self.0.lock().push(*event);
            }
        }
    }

    fn book() -> (PhoneBook, Arc<Journal>) {
        let journal = Arc::new(Journal::default());
        (PhoneBook::new(journal.clone()), journal)
    }

    fn contact(host: u8) -> PhoneContact {
        let address = std::net::SocketAddr::from(([192, 0, 2, host], 5060));
        PhoneContact {
            uri: uri(host),
            address,
            transport: Transport::Udp,
            source: address,
            user_agent: None,
        }
    }

    fn uri(host: u8) -> String {
        format!("sip:alice@192.0.2.{host}")
    }

    #[test]
    fn refreshing_keeps_the_identity_of_the_phone() {
        let (book, _) = book();
        let first = book.register("alice", contact(1), MINUTE);
        let second = book.register("alice", contact(1), MINUTE * 10);
        assert_eq!(first.id, second.id);
        assert_eq!(first.registered_at, second.registered_at);
        assert!(second.expires_at > first.expires_at);
        assert_eq!(book.phones_of("alice").len(), 1);
    }

    #[test]
    fn a_phone_that_restarts_replaces_itself() {
        let (book, _) = book();
        let restarted = |instance| PhoneContact {
            uri: format!("{};rinstance={instance}", uri(1)),
            ..contact(1)
        };
        let first = book.register("alice", restarted("a"), MINUTE);
        book.register("alice", contact(2), MINUTE);
        let second = book.register("alice", restarted("b"), MINUTE);
        assert_eq!(first.id, second.id);
        assert_eq!(book.phones_of("alice").len(), 2);

        // Same address, but over TCP: this is another program.
        let tcp = PhoneContact {
            transport: Transport::Tcp,
            uri: format!("{};transport=tcp", uri(1)),
            ..contact(1)
        };
        book.register("alice", tcp, MINUTE);
        assert_eq!(book.phones_of("alice").len(), 3);
    }

    #[test]
    fn phones_are_removed_one_by_one_or_all_together() {
        let (book, _) = book();
        book.register("alice", contact(1), MINUTE);
        book.register("alice", contact(2), MINUTE);
        let c = book.register("alice", contact(3), MINUTE);

        assert!(book.unregister("alice", &uri(1)).is_some());
        assert!(book.unregister("alice", &uri(1)).is_none());
        assert_eq!(book.unregister_id(c.id).unwrap().id, c.id);
        assert_eq!(book.unregister_all("alice").len(), 1);
        assert!(book.phones_of("alice").is_empty());
        assert!(book.phones.is_empty());
    }

    #[test]
    fn expired_phones_are_not_called() {
        let (book, journal) = book();
        book.register("alice", contact(1), Duration::ZERO);
        assert!(book.phones_of("alice").is_empty());
        assert!(book.all().is_empty());
        book.purge_expired();
        book.purge_expired();
        assert_eq!(
            *journal.0.lock(),
            [RegistrationEvent::Registered, RegistrationEvent::Expired]
        );
    }

    #[test]
    fn the_oldest_phone_leaves_when_there_are_too_many() {
        let (book, _) = book();
        for host in 0..=MAX_PHONES as u8 {
            book.register("alice", contact(host), MINUTE);
        }
        let uris: Vec<_> = book
            .phones_of("alice")
            .into_iter()
            .map(|phone| phone.contact.uri)
            .collect();
        assert_eq!(uris.len(), MAX_PHONES);
        assert_eq!(uris[0], uri(MAX_PHONES as u8));
        assert!(!uris.contains(&uri(0)));
    }
}
