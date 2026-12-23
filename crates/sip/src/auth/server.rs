use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;

use super::Credentials;
use crate::message::{Request, SipUri};
use crate::token::{hex, random_token};

/// After this delay a phone must answer a new challenge.
const NONCE_LIFETIME: Duration = Duration::from_secs(300);

/// Result of the verification of a proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    /// The proof answers a challenge that is too old, already used or not
    /// ours. It says nothing about the password.
    Stale,
    Wrong,
}

/// Challenges the phones and checks their answers.
///
/// A challenge carries its date and a signature, so the server keeps nothing
/// about the requests that are not authenticated: sending many of them does
/// not fill its memory. It only serves the address it was sent to: whoever
/// forges the source of a datagram never receives the challenge, and cannot
/// make another phone look like an attacker.
pub struct DigestServer {
    realm: String,
    opaque: String,
    secret: [u8; 32],
    /// Highest use count of each nonce that was accepted, with its date.
    used: DashMap<String, (u64, u32)>,
}

impl DigestServer {
    pub fn new(realm: &str) -> Self {
        let mut secret = [0; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        Self {
            realm: realm.to_string(),
            opaque: random_token(8),
            secret,
            used: DashMap::new(),
        }
    }

    pub fn realm(&self) -> &str {
        &self.realm
    }

    /// Value of `WWW-Authenticate`, for the phone at `source`. `stale` tells it
    /// that its password is not the problem.
    pub fn challenge(&self, source: IpAddr, stale: bool) -> String {
        format!(
            "Digest realm=\"{}\", nonce=\"{}\", opaque=\"{}\", algorithm=MD5, qop=\"auth\"{}",
            self.realm,
            self.new_nonce(source, now()),
            self.opaque,
            if stale { ", stale=true" } else { "" }
        )
    }

    /// Check the proof that `source` gives with `request`. `ha1` is `None` when
    /// the account does not exist, which looks the same as a wrong password
    /// from the outside.
    pub fn verify(
        &self,
        credentials: &Credentials,
        request: &Request,
        source: IpAddr,
        ha1: Option<&str>,
    ) -> Verdict {
        self.verify_at(credentials, request, source, ha1, now())
    }

    fn verify_at(
        &self,
        credentials: &Credentials,
        request: &Request,
        source: IpAddr,
        ha1: Option<&str>,
        now: u64,
    ) -> Verdict {
        let Some(issued) = self.issue_date(&credentials.nonce, source) else {
            return Verdict::Stale;
        };
        if now.saturating_sub(issued) > NONCE_LIFETIME.as_secs() {
            return Verdict::Stale;
        }
        // The proof covers this address: it must be the one of the request.
        let same_target = SipUri::parse(&credentials.uri)
            .is_ok_and(|uri| uri.user == request.uri.user && uri.host == request.uri.host);
        let (Some(ha1), true, true) = (ha1, credentials.realm == self.realm, same_target) else {
            return Verdict::Wrong;
        };
        let expected = credentials.expected_response(ha1, &request.method);
        if !same_text(&expected, &credentials.response.to_ascii_lowercase()) {
            return Verdict::Wrong;
        }
        let Ok(count) = u32::from_str_radix(&credentials.count, 16) else {
            return Verdict::Wrong;
        };
        // Each use of a nonce must be counted, or a captured request could be
        // sent again by someone else.
        let mut used = self
            .used
            .entry(credentials.nonce.clone())
            .or_insert((issued, 0));
        if count <= used.1 {
            return Verdict::Stale;
        }
        used.1 = count;
        Verdict::Accepted
    }

    /// Forget the nonces that are no longer accepted.
    pub fn purge(&self) {
        let now = now();
        self.used
            .retain(|_, (issued, _)| now.saturating_sub(*issued) <= NONCE_LIFETIME.as_secs());
    }

    /// `date` + random part + signature of both and of the address, in
    /// hexadecimal.
    fn new_nonce(&self, source: IpAddr, date: u64) -> String {
        let visible = format!("{date:016x}{}", random_token(8));
        format!("{visible}{}", self.signature(&visible, source))
    }

    /// Date of a nonce that this server sent to `source`, `None` for any other
    /// text.
    fn issue_date(&self, nonce: &str, source: IpAddr) -> Option<u64> {
        let (visible, signature) = nonce.split_at_checked(32)?;
        if !same_text(&self.signature(visible, source), signature) {
            return None;
        }
        u64::from_str_radix(visible.get(..16)?, 16).ok()
    }

    fn signature(&self, text: &str, source: IpAddr) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.secret)
            .unwrap_or_else(|_| unreachable!("HMAC accepts keys of any length"));
        mac.update(text.as_bytes());
        mac.update(source.to_canonical().to_string().as_bytes());
        hex(&mac.finalize().into_bytes()[..16])
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Compare without revealing, by the time it takes, where the texts differ.
fn same_text(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use super::super::{answer_challenge, credentials::md5_hex, Login};
    use super::*;
    use crate::message::Method;

    const PHONE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));

    fn request(method: Method, uri: &str) -> Request {
        Request::new(method, SipUri::parse(uri).unwrap())
    }

    fn register() -> Request {
        request(Method::Register, "sip:pbx.test")
    }

    fn prove(server: &DigestServer, password: &str) -> Credentials {
        let login = Login {
            username: "alice".into(),
            password: password.into(),
        };
        let (challenge, request) = (server.challenge(PHONE, false), register());
        let answer = answer_challenge(&challenge, &login, &request.method, &request.uri);
        Credentials::parse(&answer.unwrap()).unwrap()
    }

    fn check(server: &DigestServer, credentials: &Credentials) -> Verdict {
        let ha1 = md5_hex("alice:pbx.test:secret");
        server.verify(credentials, &register(), PHONE, Some(&ha1))
    }

    #[test]
    fn only_the_right_password_is_accepted() {
        let server = DigestServer::new("pbx.test");
        assert_eq!(check(&server, &prove(&server, "secret")), Verdict::Accepted);
        assert_eq!(check(&server, &prove(&server, "guess")), Verdict::Wrong);
        let unknown = server.verify(&prove(&server, "secret"), &register(), PHONE, None);
        assert_eq!(unknown, Verdict::Wrong);
    }

    #[test]
    fn a_proof_is_worth_one_request() {
        let server = DigestServer::new("pbx.test");
        let mut proof = prove(&server, "secret");
        assert_eq!(check(&server, &proof), Verdict::Accepted);
        assert_eq!(check(&server, &proof), Verdict::Stale);

        // The phone may use its nonce again if it counts.
        proof.count = "00000002".into();
        let ha1 = md5_hex("alice:pbx.test:secret");
        proof.response = proof.expected_response(&ha1, &Method::Register);
        assert_eq!(check(&server, &proof), Verdict::Accepted);
    }

    #[test]
    fn a_proof_is_bound_to_the_method_and_the_target() {
        let server = DigestServer::new("pbx.test");
        let ha1 = md5_hex("alice:pbx.test:secret");
        let proof = prove(&server, "secret");
        for other in [
            request(Method::Invite, "sip:pbx.test"),
            request(Method::Register, "sip:bob@pbx.test"),
        ] {
            let verdict = server.verify(&proof, &other, PHONE, Some(&ha1));
            assert_eq!(verdict, Verdict::Wrong);
        }
    }

    #[test]
    fn a_challenge_only_serves_the_address_it_was_sent_to() {
        let server = DigestServer::new("pbx.test");
        let ha1 = md5_hex("alice:pbx.test:secret");
        let verdict_at = |source: &str, password| {
            let proof = prove(&server, password);
            server.verify(&proof, &register(), source.parse().unwrap(), Some(&ha1))
        };
        assert_eq!(verdict_at("192.0.2.2", "secret"), Verdict::Stale);
        // Nothing is said of the password either.
        assert_eq!(verdict_at("192.0.2.2", "guess"), Verdict::Stale);
        // The same address, as a socket open to both versions of IP shows it.
        assert_eq!(verdict_at("::ffff:192.0.2.1", "secret"), Verdict::Accepted);
    }

    #[test]
    fn nonces_expire_and_cannot_be_forged() {
        let server = DigestServer::new("pbx.test");
        let mut proof = prove(&server, "secret");
        let ha1 = md5_hex("alice:pbx.test:secret");
        let later = now() + NONCE_LIFETIME.as_secs() + 1;
        assert_eq!(
            server.verify_at(&proof, &register(), PHONE, Some(&ha1), later),
            Verdict::Stale
        );
        for forged in [
            "",
            "é",
            &"0f".repeat(32),
            &DigestServer::new("pbx.test").new_nonce(PHONE, now()),
        ] {
            proof.nonce = forged.to_string();
            assert_eq!(check(&server, &proof), Verdict::Stale, "{forged}");
        }
        assert!(server.used.is_empty());
    }
}
