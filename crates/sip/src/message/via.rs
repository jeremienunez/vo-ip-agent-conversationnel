use std::fmt;

use super::uri::{split_host_port, write_host_port};
use super::{Params, ParseError};

/// One hop of the path a request followed. Its response goes back through it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Via {
    /// `UDP`, `TCP` or `TLS`, in uppercase.
    pub transport: String,
    pub host: String,
    pub port: Option<u16>,
    pub params: Params,
}

impl Via {
    /// Start of the branches that identify a transaction by themselves
    /// (RFC 3261 §8.1.1.7).
    pub const MAGIC_COOKIE: &'static str = "z9hG4bK";

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        const INVALID: ParseError = ParseError::new("Via is not valid");

        let (hop, params) = match text.split_once(';') {
            Some((hop, params)) => (hop, Params::parse(params)),
            None => (text, Params::default()),
        };
        let (protocol, sent_by) = hop
            .trim()
            .split_once(|c: char| c.is_ascii_whitespace())
            .ok_or(INVALID)?;
        let mut protocol = protocol.split('/');
        let (Some(name), Some("2.0"), Some(transport), None) = (
            protocol.next(),
            protocol.next(),
            protocol.next(),
            protocol.next(),
        ) else {
            return Err(INVALID);
        };
        if !name.eq_ignore_ascii_case("SIP") || !super::method::is_token(transport) {
            return Err(INVALID);
        }
        let (host, port) = split_host_port(sent_by.trim()).ok_or(INVALID)?;
        Ok(Self {
            transport: transport.to_ascii_uppercase(),
            host: host.to_ascii_lowercase(),
            port,
            params,
        })
    }

    pub fn branch(&self) -> Option<&str> {
        self.params.get("branch")
    }
}

impl fmt::Display for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SIP/2.0/{} ", self.transport)?;
        write_host_port(f, &self.host, self.port)?;
        write!(f, "{}", self.params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hops_are_read_and_written_back() {
        for text in [
            "SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bK1;rport",
            "SIP/2.0/TLS [2001:db8::1];branch=z9hG4bK2;received=192.0.2.9",
        ] {
            assert_eq!(Via::parse(text).unwrap().to_string(), text);
        }
        for text in [
            "",
            "SIP/2.0/UDP",
            "SIP/3.0/UDP h",
            "HTTP/2.0/UDP h",
            "SIP/2.0/UDP a:b",
        ] {
            assert!(Via::parse(text).is_err(), "{text}");
        }
    }
}
