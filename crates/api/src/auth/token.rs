use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use time::OffsetDateTime;

use voip_common::{Result, VoipError};

use super::{Claims, Role};

const ISSUER: &str = "voip-api";
const ALGORITHM: &str = "HS256";
/// HS256 keys shorter than the hash output weaken the signature (RFC 7518 §3.2).
const MIN_SECRET_BYTES: usize = 32;
/// Difference tolerated between the clocks of two machines.
const LEEWAY_SECS: i64 = 5;

/// Signs and checks the access tokens: `header.claims.signature`, each in
/// Base64 (RFC 7519).
#[derive(Clone)]
pub struct JwtKeys {
    mac: Hmac<Sha256>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    /// Extensions that must be understood: there are none here.
    crit: Option<serde_json::Value>,
}

impl JwtKeys {
    pub fn new(secret: &str) -> Result<Self> {
        if secret.len() < MIN_SECRET_BYTES {
            return Err(VoipError::Config(format!(
                "JWT_SECRET must have at least {MIN_SECRET_BYTES} characters"
            )));
        }
        let mac = Hmac::new_from_slice(secret.as_bytes())
            .map_err(|error| VoipError::Config(format!("JWT_SECRET refused: {error}")))?;
        Ok(Self { mac })
    }

    /// Issue a token valid for `ttl_secs`.
    pub fn issue(&self, subject: &str, role: Role, ttl_secs: u32) -> Result<String> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        self.sign(&Claims {
            sub: subject.to_string(),
            role,
            iss: ISSUER.to_string(),
            iat: now,
            exp: now + i64::from(ttl_secs),
        })
    }

    /// Check a token and return its content. The error does not tell what is
    /// wrong: it would only help someone who forges one.
    pub fn verify(&self, token: &str) -> Result<Claims> {
        self.read(token)
            .filter(|claims| claims.iss == ISSUER)
            .filter(|claims| claims.exp > OffsetDateTime::now_utc().unix_timestamp() - LEEWAY_SECS)
            .ok_or_else(|| VoipError::Auth("invalid or expired token".into()))
    }

    fn sign(&self, claims: &Claims) -> Result<String> {
        let header = format!(r#"{{"alg":"{ALGORITHM}","typ":"JWT"}}"#);
        let claims = serde_json::to_vec(claims)
            .map_err(|error| VoipError::Internal(format!("token not written: {error}")))?;
        let content = format!("{}.{}", BASE64.encode(header), BASE64.encode(claims));
        let signature = self.mac.clone().chain_update(&content).finalize();
        let signature = BASE64.encode(signature.into_bytes());
        Ok(format!("{content}.{signature}"))
    }

    /// Content of a token whose signature is right.
    fn read(&self, token: &str) -> Option<Claims> {
        let (content, signature) = token.rsplit_once('.')?;
        let (header, claims) = content.split_once('.')?;
        // Nothing is interpreted before the signature is known to be ours. The
        // comparison takes the same time whatever the difference is.
        let signature = BASE64.decode(signature).ok()?;
        let mac = self.mac.clone().chain_update(content);
        mac.verify_slice(&signature).ok()?;

        let header: Header = serde_json::from_slice(&BASE64.decode(header).ok()?).ok()?;
        if header.alg != ALGORITHM || header.crit.is_some() {
            return None;
        }
        serde_json::from_slice(&BASE64.decode(claims).ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    fn keys() -> JwtKeys {
        JwtKeys::new(SECRET).unwrap()
    }

    fn claims(iss: &str, exp: i64) -> Claims {
        Claims {
            sub: "alice".into(),
            role: Role::Admin,
            iss: iss.into(),
            iat: 0,
            exp,
        }
    }

    #[test]
    fn issued_tokens_are_accepted() {
        let token = keys().issue("alice", Role::Agent, 60).unwrap();
        let claims = keys().verify(&token).unwrap();
        assert_eq!(claims.sub, "alice");
        assert_eq!(claims.role, Role::Agent);
    }

    /// Token signed by another implementation (Python), with the same secret.
    #[test]
    fn the_format_is_the_one_of_everyone() {
        let token = [
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "eyJzdWIiOiJhbGljZSIsInJvbGUiOiJhZ2VudCIsImlzcyI6InZvaXAtYXBpIiwiaWF0IjowLCJleHAiOjQxMDI0NDQ4MDB9",
            "VRRIF22xjGMcOFS0keIBP5uDWZ__gRYviedEjy13ivw",
        ]
        .join(".");
        assert_eq!(keys().verify(&token).unwrap().sub, "alice");
    }

    #[test]
    fn forged_tokens_are_refused() {
        let other = JwtKeys::new("ffffffffffffffffffffffffffffffff").unwrap();
        let forged = other.issue("alice", Role::Admin, 60).unwrap();
        assert!(keys().verify(&forged).is_err());

        // The claims of an administrator, without signature or with another's.
        let valid = keys().issue("alice", Role::Admin, 60).unwrap();
        let parts: Vec<&str> = valid.split('.').collect();
        let unsigned = BASE64.encode(r#"{"alg":"none"}"#);
        for token in [
            format!("{unsigned}.{}.", parts[1]),
            format!("{unsigned}.{}.{}", parts[1], parts[2]),
            format!("{}.{}.", parts[0], parts[1]),
            format!("{}.{}", parts[0], parts[1]),
            format!("{}.{}.{}", parts[0], parts[1], &parts[2][1..]),
            String::new(),
            "..".into(),
        ] {
            assert!(keys().verify(&token).is_err(), "{token}");
        }
    }

    #[test]
    fn expired_tokens_and_those_of_others_are_refused() {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        for (iss, exp, accepted) in [
            (ISSUER, now + 60, true),
            (ISSUER, now - 60, false),
            ("someone-else", now + 60, false),
        ] {
            let token = keys().sign(&claims(iss, exp)).unwrap();
            assert_eq!(keys().verify(&token).is_ok(), accepted, "{iss} {exp}");
        }
    }
}
