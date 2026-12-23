use std::fmt;

use super::{Params, ParseError};

/// A `sip:` or `sips:` address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SipUri {
    /// `sips:`
    pub secure: bool,
    pub user: Option<String>,
    /// Lowercase, without the brackets of an IPv6 address.
    pub host: String,
    pub port: Option<u16>,
    pub params: Params,
    /// What follows `?`, still percent-encoded.
    pub headers: Option<String>,
}

impl SipUri {
    /// Address of a host, or of one of its users.
    pub fn new(user: Option<&str>, host: &str, port: Option<u16>) -> Self {
        Self {
            secure: false,
            user: user.map(str::to_string),
            host: host.to_ascii_lowercase(),
            port,
            params: Params::default(),
            headers: None,
        }
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        const INVALID: ParseError = ParseError::new("the SIP address is not valid");

        let text = text.trim();
        if text
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'<')
        {
            return Err(INVALID);
        }
        let (scheme, rest) = text.split_once(':').ok_or(INVALID)?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "sip" => false,
            "sips" => true,
            _ => {
                return Err(ParseError::new(
                    "only sip: and sips: addresses are supported",
                ))
            }
        };
        let (rest, headers) = match rest.split_once('?') {
            Some((rest, headers)) => (rest, Some(headers.to_string())),
            None => (rest, None),
        };
        let (user, rest) = match rest.rsplit_once('@') {
            Some((user_info, rest)) => {
                // `user:password@` is deprecated but still allowed.
                let user = user_info.split(':').next().unwrap_or_default();
                if user.is_empty() {
                    return Err(INVALID);
                }
                (Some(user.to_string()), rest)
            }
            None => (None, rest),
        };
        let (host_port, params) = match rest.split_once(';') {
            Some((host_port, params)) => (host_port, Params::parse(params)),
            None => (rest, Params::default()),
        };
        let (host, port) = split_host_port(host_port).ok_or(INVALID)?;
        Ok(Self {
            secure,
            user,
            host: host.to_ascii_lowercase(),
            port,
            params,
            headers,
        })
    }

    /// Value of a header carried by the URI, such as `Replaces` in `Refer-To`.
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers.as_deref()?.split('&').find_map(|entry| {
            let (key, value) = entry.split_once('=')?;
            key.eq_ignore_ascii_case(name)
                .then(|| percent_decode(value))
        })
    }
}

impl fmt::Display for SipUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.secure { "sips:" } else { "sip:" })?;
        if let Some(user) = &self.user {
            write!(f, "{user}@")?;
        }
        write_host_port(f, &self.host, self.port)?;
        write!(f, "{}", self.params)?;
        match &self.headers {
            Some(headers) => write!(f, "?{headers}"),
            None => Ok(()),
        }
    }
}

/// Split `host`, `host:port`, `[v6]` or `[v6]:port`.
pub(super) fn split_host_port(text: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, tail) = rest.split_once(']')?;
            host.parse::<std::net::Ipv6Addr>().ok()?;
            match tail {
                "" => (host, None),
                _ => (host, Some(tail.strip_prefix(':')?)),
            }
        }
        None => match text.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        },
    };
    let valid = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b));
    if !valid {
        return None;
    }
    match port {
        Some(port) => Some((host, Some(port.parse().ok()?))),
        None => Some((host, None)),
    }
}

pub(super) fn write_host_port(
    f: &mut fmt::Formatter<'_>,
    host: &str,
    port: Option<u16>,
) -> fmt::Result {
    if host.contains(':') {
        write!(f, "[{host}]")?;
    } else {
        f.write_str(host)?;
    }
    match port {
        Some(port) => write!(f, ":{port}"),
        None => Ok(()),
    }
}

/// Decode `%XX`. A malformed sequence is kept as it is.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(value) => {
                decoded.push(value);
                index += 3;
            }
            None => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_forms_are_read_and_written_back() {
        for text in [
            "sip:pbx.example",
            "sip:alice@pbx.example",
            "sips:bob@192.0.2.1:5061;transport=tls;lr",
            "sip:+33123@[2001:db8::1]:5070",
            "sip:carol@pbx.example?Replaces=a%40b%3Bto-tag%3D1",
        ] {
            assert_eq!(SipUri::parse(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn hosts_are_lowercase_and_passwords_are_dropped() {
        let uri = SipUri::parse("SIP:Alice:secret@PBX.Example").unwrap();
        assert_eq!(uri.to_string(), "sip:Alice@pbx.example");
    }

    #[test]
    fn invalid_addresses_are_refused() {
        for text in [
            "",
            "alice",
            "tel:+33123",
            "sip:",
            "sip:@h",
            "sip:a@h:port",
            "sip:a@h:99999",
            "sip:a@[::1",
            "sip:a@[zz]",
            "sip:a@h\r\nVia: x",
            "sip:a b@h",
        ] {
            assert!(SipUri::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn headers_of_the_uri_are_decoded() {
        let uri = SipUri::parse("sip:c@h?x=1&Replaces=id%40h%3Bto-tag%3Da%3Bfrom-tag%3Db").unwrap();
        assert_eq!(uri.header("replaces").unwrap(), "id@h;to-tag=a;from-tag=b");
        assert_eq!(uri.header("missing"), None);
        assert_eq!(percent_decode("100%"), "100%");
    }
}
