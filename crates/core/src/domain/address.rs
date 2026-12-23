use std::fmt;

/// Address of a subscriber: `sip:user@host`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    pub user: String,
    /// Lowercase, without the brackets of an IPv6 address.
    pub host: String,
}

impl Address {
    pub fn new(user: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            host: host.into().to_ascii_lowercase(),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "sip:{}@[{}]", self.user, self.host)
        } else {
            write!(f, "sip:{}@{}", self.user, self.host)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_sip_uris() {
        assert_eq!(
            Address::new("bob", "PBX.test").to_string(),
            "sip:bob@pbx.test"
        );
        assert_eq!(Address::new("bob", "::1").to_string(), "sip:bob@[::1]");
    }
}
