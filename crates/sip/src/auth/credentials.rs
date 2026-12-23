use md5::{Digest, Md5};

use crate::message::{Method, Params};
use crate::token::hex;

/// Name and password of a subscriber.
#[derive(Clone)]
pub struct Login {
    pub username: String,
    pub password: String,
}

/// What a phone sends in `Authorization`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub realm: String,
    pub nonce: String,
    pub uri: String,
    pub response: String,
    pub cnonce: String,
    /// How many times the phone used this nonce, in hexadecimal.
    pub count: String,
}

impl Credentials {
    /// Read the value of an `Authorization` header. `None` for another scheme,
    /// another algorithm than MD5, or without `qop=auth`, which protects
    /// against replays.
    pub fn parse(value: &str) -> Option<Self> {
        let params = digest_params(value)?;
        let get = |name| params.get(name).map(unquote);
        if get("algorithm").is_some_and(|name| !name.eq_ignore_ascii_case("MD5"))
            || !get("qop")?.eq_ignore_ascii_case("auth")
        {
            return None;
        }
        Some(Self {
            username: get("username")?,
            realm: get("realm")?,
            nonce: get("nonce")?,
            uri: get("uri")?,
            response: get("response")?,
            cnonce: get("cnonce")?,
            count: get("nc")?,
        })
    }

    /// Response expected from someone who knows `ha1`, the MD5 of
    /// `username:realm:password`.
    pub fn expected_response(&self, ha1: &str, method: &Method) -> String {
        let ha2 = md5_hex(&format!("{method}:{}", self.uri));
        md5_hex(&format!(
            "{ha1}:{}:{}:{}:auth:{ha2}",
            self.nonce, self.count, self.cnonce
        ))
    }
}

/// Parameters of a `Digest a=b, c=d` value.
pub(super) fn digest_params(value: &str) -> Option<Params> {
    let (scheme, params) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Digest") {
        return None;
    }
    // Same syntax as the other parameters, but separated by commas.
    let mut quoted = false;
    let params: String = params
        .chars()
        .map(|c| {
            if c == '"' {
                quoted = !quoted;
            }
            if c == ',' && !quoted {
                ';'
            } else {
                c
            }
        })
        .collect();
    Some(Params::parse(&params))
}

pub(super) fn unquote(value: &str) -> String {
    value.trim_matches('"').to_string()
}

pub(super) fn md5_hex(text: &str) -> String {
    hex(&Md5::digest(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rfc_2617_example_gives_the_published_response() {
        let credentials = Credentials::parse(
            "Digest username=\"Mufasa\", realm=\"testrealm@host.com\", \
             nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", uri=\"/dir/index.html\", \
             qop=auth, nc=00000001, cnonce=\"0a4f113b\", \
             response=\"6629fae49393a05397450978507c4ef1\", opaque=\"x,y\"",
        )
        .unwrap();
        let ha1 = md5_hex("Mufasa:testrealm@host.com:Circle Of Life");
        let method = Method::Other("GET".into());
        assert_eq!(
            credentials.expected_response(&ha1, &method),
            credentials.response
        );
    }

    #[test]
    fn weak_or_foreign_schemes_are_ignored() {
        let complete = "username=\"a\", realm=\"r\", nonce=\"n\", uri=\"u\", response=\"x\", \
                        cnonce=\"c\", nc=00000001";
        assert!(Credentials::parse(&format!("Digest {complete}, qop=auth")).is_some());
        assert!(Credentials::parse(&format!("Digest {complete}")).is_none());
        assert!(Credentials::parse(&format!("Basic {complete}, qop=auth")).is_none());
        let sha = format!("Digest {complete}, qop=auth, algorithm=SHA-256");
        assert!(Credentials::parse(&sha).is_none());
        assert!(Credentials::parse("Digest").is_none());
    }
}
