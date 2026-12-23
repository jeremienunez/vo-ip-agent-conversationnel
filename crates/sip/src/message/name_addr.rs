use std::fmt;

use super::{Params, ParseError, SipUri};

/// Value of `From`, `To`, `Contact` and `Refer-To`:
/// `"Display name" <sip:user@host>;param=value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameAddr {
    pub display_name: Option<String>,
    pub uri: SipUri,
    pub params: Params,
}

impl NameAddr {
    pub fn new(uri: SipUri) -> Self {
        Self {
            display_name: None,
            uri,
            params: Params::default(),
        }
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        const UNCLOSED: ParseError = ParseError::new("an address bracket is not closed");

        let text = text.trim();
        let Some(open) = opening_bracket(text) else {
            // Without brackets, the parameters belong to the header and not to
            // the URI (RFC 3261 §20).
            let (uri, params) = match text.split_once(';') {
                Some((uri, params)) => (uri, Params::parse(params)),
                None => (text, Params::default()),
            };
            return Ok(Self {
                display_name: None,
                uri: SipUri::parse(uri)?,
                params,
            });
        };
        let (name, rest) = (text[..open].trim(), &text[open + 1..]);
        let (uri, params) = rest.split_once('>').ok_or(UNCLOSED)?;
        let name = name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .map_or_else(|| name.to_string(), unescape);
        Ok(Self {
            display_name: Some(name).filter(|name| !name.is_empty()),
            uri: SipUri::parse(uri)?,
            params: Params::parse(params),
        })
    }

    /// Identifier given to this side of the dialog.
    pub fn tag(&self) -> Option<&str> {
        self.params.get("tag")
    }

    #[must_use]
    pub fn with_tag(mut self, tag: &str) -> Self {
        self.params.set("tag", Some(tag));
        self
    }
}

impl fmt::Display for NameAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(name) = &self.display_name {
            let name = name.replace('\\', "\\\\").replace('"', "\\\"");
            write!(f, "\"{name}\" ")?;
        }
        write!(f, "<{}>{}", self.uri, self.params)
    }
}

/// Position of the `<` that opens the URI, outside the quoted name.
fn opening_bracket(text: &str) -> Option<usize> {
    let (mut quoted, mut escaped) = (false, false);
    text.char_indices().find_map(|(index, c)| {
        if escaped {
            escaped = false;
            return None;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => return Some(index),
            _ => {}
        }
        None
    })
}

fn unescape(text: &str) -> String {
    let mut escaped = false;
    text.chars()
        .filter(|c| {
            escaped = !escaped && *c == '\\';
            !escaped
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_belong_to_the_header_or_to_the_uri() {
        let bare = NameAddr::parse("sip:alice@h;tag=1").unwrap();
        assert_eq!(bare.tag(), Some("1"));
        assert!(bare.uri.params.is_empty());

        let bracketed = NameAddr::parse("<sip:alice@h;transport=tcp>;tag=2").unwrap();
        assert_eq!(bracketed.tag(), Some("2"));
        assert_eq!(bracketed.uri.params.get("transport"), Some("tcp"));
    }

    #[test]
    fn display_names_survive_quotes_and_brackets() {
        let text = r#""Al \"<ice>\" \\ B" <sip:alice@h>;tag=1"#;
        let address = NameAddr::parse(text).unwrap();
        assert_eq!(address.display_name.as_deref(), Some(r#"Al "<ice>" \ B"#));
        assert_eq!(address.to_string(), text);
        let token = NameAddr::parse("Alice <sip:alice@h>").unwrap();
        assert_eq!(token.display_name.as_deref(), Some("Alice"));
    }

    #[test]
    fn broken_addresses_are_refused() {
        for text in ["", "<sip:a@h", "\"Alice <sip:a@h>", "<tel:1>"] {
            assert!(NameAddr::parse(text).is_err(), "{text}");
        }
    }
}
