use std::fmt;

use super::ParseError;

/// Method of a request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Method {
    Invite,
    Ack,
    Bye,
    Cancel,
    Register,
    Options,
    Refer,
    Notify,
    Info,
    Update,
    /// Valid, but unknown to this stack.
    Other(String),
}

impl Method {
    /// Methods this stack handles, as listed in `Allow`.
    pub const ALLOWED: &'static str =
        "INVITE, ACK, BYE, CANCEL, REGISTER, OPTIONS, REFER, NOTIFY, INFO, UPDATE";

    pub fn as_str(&self) -> &str {
        match self {
            Self::Invite => "INVITE",
            Self::Ack => "ACK",
            Self::Bye => "BYE",
            Self::Cancel => "CANCEL",
            Self::Register => "REGISTER",
            Self::Options => "OPTIONS",
            Self::Refer => "REFER",
            Self::Notify => "NOTIFY",
            Self::Info => "INFO",
            Self::Update => "UPDATE",
            Self::Other(name) => name,
        }
    }

    /// Read a method. The comparison is case-sensitive (RFC 3261 §7.1).
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        Ok(match text {
            "INVITE" => Self::Invite,
            "ACK" => Self::Ack,
            "BYE" => Self::Bye,
            "CANCEL" => Self::Cancel,
            "REGISTER" => Self::Register,
            "OPTIONS" => Self::Options,
            "REFER" => Self::Refer,
            "NOTIFY" => Self::Notify,
            "INFO" => Self::Info,
            "UPDATE" => Self::Update,
            _ if is_token(text) => Self::Other(text.to_string()),
            _ => return Err(ParseError::new("the method is not valid")),
        })
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `token` of the SIP grammar (RFC 3261 §25.1).
pub(super) fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.!%*_+`'~".contains(&b))
}
