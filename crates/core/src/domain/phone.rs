use std::net::SocketAddr;

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// How the messages reach a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
    /// Encrypted: the keys of the audio can be exchanged safely.
    Tls,
}

/// Where a phone can be called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneContact {
    /// Contact exactly as the phone gave it.
    pub uri: String,
    /// Where the messages for this phone must be sent.
    pub address: SocketAddr,
    pub transport: Transport,
    /// Where its last registration came from.
    pub source: SocketAddr,
    pub user_agent: Option<String>,
}

impl PhoneContact {
    /// Whether both were given by one phone.
    pub fn is_same_phone(&self, other: &Self) -> bool {
        self.uri == other.uri
            || (self.address == other.address && self.transport == other.transport)
    }
}

/// A registered phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    pub id: Uuid,
    pub user: String,
    pub contact: PhoneContact,
    pub registered_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}
