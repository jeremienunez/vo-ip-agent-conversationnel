//! The small part of SIP URIs that call routing needs.

use std::fmt;

/// `user@host[:port]` extracted from a SIP URI or a name-addr header value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SipAddress {
    pub user: String,
    /// Lowercase host, without the brackets of an IPv6 literal.
    pub host: String,
    pub port: Option<u16>,
}

impl SipAddress {
    /// Build an address without port.
    pub fn new(user: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            host: host.into().to_ascii_lowercase(),
            port: None,
        }
    }

    /// Parse `sip:user@host:port;params`, optionally wrapped in a name-addr
    /// (`"Name" <sip:…>;tag=…`). Returns `None` for other schemes and for URIs
    /// without user part, which cannot designate a subscriber.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        let uri = match value.rfind('<') {
            Some(start) => {
                let inner = &value[start + 1..];
                &inner[..inner.find('>')?]
            }
            None => value,
        };
        let (scheme, rest) = uri.split_once(':')?;
        if !scheme.eq_ignore_ascii_case("sip") && !scheme.eq_ignore_ascii_case("sips") {
            return None;
        }
        let (user_info, host_part) = rest.split_once('@')?;
        // `user:password@` is deprecated by RFC 3261 but still parses.
        let user = user_info.split([':', ';']).next().unwrap_or_default();
        let host_port = host_part.split([';', '?']).next().unwrap_or_default();
        let (host, port) = split_host_port(host_port)?;
        if user.is_empty() || host.is_empty() {
            return None;
        }
        Some(Self {
            user: user.to_string(),
            host: host.to_ascii_lowercase(),
            port,
        })
    }
}

impl fmt::Display for SipAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sip:{}@", self.user)?;
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        match self.port {
            Some(port) => write!(f, ":{port}"),
            None => Ok(()),
        }
    }
}

fn split_host_port(value: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        return match tail.strip_prefix(':') {
            Some(port) => Some((host, Some(port.parse().ok()?))),
            None if tail.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match value.split_once(':') {
        Some((host, port)) => Some((host, Some(port.parse().ok()?))),
        None => Some((value, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_usual_forms() {
        let cases = [
            ("sip:alice@example.com", "alice", "example.com", None),
            (
                "SIPS:bob@Example.COM:5061;transport=tls",
                "bob",
                "example.com",
                Some(5061),
            ),
            (
                "\"Al <ice>\" <sip:alice@10.0.0.1:5060>;tag=1",
                "alice",
                "10.0.0.1",
                Some(5060),
            ),
            (
                "sip:1001:pw@[2001:db8::1]:5070",
                "1001",
                "2001:db8::1",
                Some(5070),
            ),
            (
                "sip:carol@example.com?subject=x",
                "carol",
                "example.com",
                None,
            ),
        ];
        for (input, user, host, port) in cases {
            let address = SipAddress::parse(input).unwrap_or_else(|| panic!("{input}"));
            assert_eq!(
                (address.user.as_str(), address.host.as_str(), address.port),
                (user, host, port)
            );
        }
    }

    #[test]
    fn rejects_what_is_not_a_subscriber() {
        for input in [
            "",
            "*",
            "tel:+33123",
            "sip:example.com",
            "sip:@example.com",
            "sip:a@",
            "sip:a@h:port",
            "<sip:a@h",
        ] {
            assert_eq!(SipAddress::parse(input), None, "{input}");
        }
    }

    #[test]
    fn display_can_be_parsed_back() {
        for input in ["sip:a@example.com", "sip:a@[::1]:5060"] {
            assert_eq!(SipAddress::parse(input).unwrap().to_string(), input);
        }
    }
}
