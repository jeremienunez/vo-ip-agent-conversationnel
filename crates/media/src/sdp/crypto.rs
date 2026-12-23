use std::fmt;

use crate::srtp::{KeyMaterial, Suite};

/// `a=crypto`: how a phone encrypts what it sends (RFC 4568).
#[derive(Clone, PartialEq, Eq)]
pub struct CryptoLine {
    /// Number that the answer repeats to accept this line.
    pub tag: u32,
    pub suite: Suite,
    pub key: KeyMaterial,
}

impl CryptoLine {
    /// Read `1 AES_CM_128_HMAC_SHA1_80 inline:<key>|2^48`. `None` for what this
    /// stack does not support: other suites, key changes, session parameters.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_ascii_whitespace();
        let tag = words.next()?.parse().ok()?;
        let suite = Suite::parse(words.next()?)?;
        let key = words.next()?.strip_prefix("inline:")?;
        // Several keys, or an identifier in each packet.
        if words.next().is_some() || key.contains(';') || key.contains(':') {
            return None;
        }
        let key = KeyMaterial::from_base64(key.split('|').next()?)?;
        Some(Self { tag, suite, key })
    }
}

impl fmt::Display for CryptoLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (tag, suite) = (self.tag, self.suite.as_str());
        write!(f, "{tag} {suite} inline:{}", self.key.to_base64())
    }
}

/// The key stays out of the logs.
impl fmt::Debug for CryptoLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CryptoLine({} {:?})", self.tag, self.suite)
    }
}
