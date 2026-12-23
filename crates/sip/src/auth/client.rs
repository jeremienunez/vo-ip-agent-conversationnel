use super::credentials::{digest_params, md5_hex, unquote};
use super::{Credentials, Login};
use crate::message::{Method, SipUri};
use crate::token::random_token;

/// Answer the `challenge` of a server (`WWW-Authenticate` or
/// `Proxy-Authenticate`). `None` when it asks for something else than
/// Digest MD5.
pub fn answer_challenge(
    challenge: &str,
    login: &Login,
    method: &Method,
    uri: &SipUri,
) -> Option<String> {
    let params = digest_params(challenge)?;
    let get = |name| params.get(name).map(unquote);
    if get("algorithm").is_some_and(|name| !name.eq_ignore_ascii_case("MD5")) {
        return None;
    }
    let mut credentials = Credentials {
        username: login.username.clone(),
        realm: get("realm")?,
        nonce: get("nonce")?,
        uri: uri.to_string(),
        response: String::new(),
        cnonce: random_token(8),
        count: "00000001".into(),
    };
    let ha1 = md5_hex(&format!(
        "{}:{}:{}",
        login.username, credentials.realm, login.password
    ));
    credentials.response = credentials.expected_response(&ha1, method);
    let Credentials {
        username,
        realm,
        nonce,
        uri,
        response,
        cnonce,
        count,
    } = credentials;
    let opaque = get("opaque")
        .map(|opaque| format!(", opaque=\"{opaque}\""))
        .unwrap_or_default();
    Some(format!(
        "Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
         response=\"{response}\", cnonce=\"{cnonce}\", nc={count}, qop=auth, \
         algorithm=MD5{opaque}"
    ))
}
