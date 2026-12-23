//! Headers of a message, in the order they were received.

use std::borrow::Cow;
use std::fmt;

use super::params::split_outside_quotes;

pub const ACCEPT: &str = "Accept";
pub const ALLOW: &str = "Allow";
pub const AUTHORIZATION: &str = "Authorization";
pub const CALL_ID: &str = "Call-ID";
pub const CONTACT: &str = "Contact";
pub const CONTENT_LENGTH: &str = "Content-Length";
pub const CONTENT_TYPE: &str = "Content-Type";
pub const CSEQ: &str = "CSeq";
pub const EVENT: &str = "Event";
pub const EXPIRES: &str = "Expires";
pub const FROM: &str = "From";
pub const MAX_FORWARDS: &str = "Max-Forwards";
pub const MIN_EXPIRES: &str = "Min-Expires";
pub const PROXY_AUTHENTICATE: &str = "Proxy-Authenticate";
pub const PROXY_AUTHORIZATION: &str = "Proxy-Authorization";
pub const RECORD_ROUTE: &str = "Record-Route";
pub const REFER_TO: &str = "Refer-To";
pub const REFERRED_BY: &str = "Referred-By";
pub const REQUIRE: &str = "Require";
pub const RETRY_AFTER: &str = "Retry-After";
pub const ROUTE: &str = "Route";
pub const SUBSCRIPTION_STATE: &str = "Subscription-State";
pub const SUPPORTED: &str = "Supported";
pub const TIMESTAMP: &str = "Timestamp";
pub const TO: &str = "To";
pub const UNSUPPORTED: &str = "Unsupported";
pub const USER_AGENT: &str = "User-Agent";
pub const VIA: &str = "Via";
pub const WWW_AUTHENTICATE: &str = "WWW-Authenticate";

/// One-letter names (RFC 3261 §7.3.3 and the RFC that define each header).
const COMPACT: [(&str, &str); 11] = [
    ("c", CONTENT_TYPE),
    ("f", FROM),
    ("i", CALL_ID),
    ("k", SUPPORTED),
    ("l", CONTENT_LENGTH),
    ("m", CONTACT),
    ("o", EVENT),
    ("r", REFER_TO),
    ("b", REFERRED_BY),
    ("t", TO),
    ("v", VIA),
];

/// Full name of a header that may be written in its compact form.
pub fn full_name(name: &str) -> &str {
    COMPACT
        .iter()
        .find(|(compact, _)| compact.eq_ignore_ascii_case(name))
        .map_or(name, |(_, full)| full)
}

/// Ordered list of headers. Names are compared without case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Headers(Vec<(Cow<'static, str>, String)>);

impl Headers {
    /// First value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Value of each line called `name`.
    pub fn lines<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every element of a header that is a comma-separated list, whatever the
    /// number of lines it is spread over.
    pub fn list<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.lines(name)
            .flat_map(|line| split_outside_quotes(line, ','))
            .map(str::trim)
            .filter(|element| !element.is_empty())
    }

    /// Add a line after the others.
    pub fn push(&mut self, name: impl Into<Cow<'static, str>>, value: impl fmt::Display) {
        self.0.push((name.into(), single_line(value)));
    }

    /// Add a line before the others.
    pub fn push_first(&mut self, name: impl Into<Cow<'static, str>>, value: impl fmt::Display) {
        self.0.insert(0, (name.into(), single_line(value)));
    }

    /// Replace every line called `name` by one, which keeps the place of the
    /// first.
    pub fn set(&mut self, name: &'static str, value: impl fmt::Display) {
        let value = single_line(value);
        let mut value = Some(value);
        self.0.retain_mut(|(key, current)| {
            if !key.eq_ignore_ascii_case(name) {
                return true;
            }
            value.take().is_some_and(|value| {
                *current = value;
                true
            })
        });
        if let Some(value) = value {
            self.0.push((name.into(), value));
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_ref(), value.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.iter()
            .try_for_each(|(name, value)| write!(f, "{name}: {value}\r\n"))
    }
}

/// A line break in a value would let its author write headers of their own.
fn single_line(value: impl fmt::Display) -> String {
    let value = value.to_string();
    if value.contains(['\r', '\n']) {
        value.replace(['\r', '\n'], " ")
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_read_across_lines() {
        let mut headers = Headers::default();
        headers.push(VIA, "a, b");
        headers.push(TO, "x");
        headers.push("via", "c");
        assert_eq!(headers.list(VIA).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(headers.get("VIA"), Some("a, b"));
    }

    #[test]
    fn setting_a_header_replaces_all_its_lines() {
        let mut headers = Headers::default();
        for value in ["1", "2"] {
            headers.push(VIA, value);
        }
        headers.push(TO, "x");
        headers.set(VIA, "3");
        headers.set(EXPIRES, 60);
        assert_eq!(headers.to_string(), "Via: 3\r\nTo: x\r\nExpires: 60\r\n");
    }

    #[test]
    fn a_value_cannot_add_a_header() {
        let mut headers = Headers::default();
        headers.push(USER_AGENT, "x\r\nVia: evil");
        assert_eq!(headers.to_string(), "User-Agent: x  Via: evil\r\n");
    }
}
