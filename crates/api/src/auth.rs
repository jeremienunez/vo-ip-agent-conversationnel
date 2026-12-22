//! Access tokens (JWT, HS256).

use std::str::FromStr;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use chrono::Utc;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

use voip_common::{Result, VoipError};

use crate::error::ApiError;
use crate::AppState;

const ISSUER: &str = "voip-api";
/// HS256 keys shorter than the hash output weaken the signature (RFC 7518 §3.2).
const MIN_SECRET_BYTES: usize = 32;

/// What the bearer of a token may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Everything.
    Admin,
    /// Only the calls of the subscriber named by the token.
    Agent,
}

impl FromStr for Role {
    type Err = VoipError;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "admin" => Ok(Self::Admin),
            "agent" => Ok(Self::Agent),
            _ => Err(VoipError::Validation(
                "the role must be admin or agent".into(),
            )),
        }
    }
}

/// Content of an access token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// SIP username for an agent, free name for an administrator.
    pub sub: String,
    pub role: Role,
    pub iss: String,
    pub iat: i64,
    pub exp: i64,
}

impl Claims {
    /// Fail unless the token belongs to an administrator.
    pub fn require_admin(&self) -> std::result::Result<(), ApiError> {
        match self.role {
            Role::Admin => Ok(()),
            Role::Agent => Err(ApiError::forbidden("administrator role required")),
        }
    }

    /// Fail unless the bearer may act on a call between `parties`.
    pub fn require_party(&self, parties: &[&str]) -> std::result::Result<(), ApiError> {
        if self.role == Role::Admin || parties.contains(&self.sub.as_str()) {
            Ok(())
        } else {
            Err(ApiError::forbidden(
                "this call belongs to other subscribers",
            ))
        }
    }
}

/// Signing key.
#[derive(Clone)]
pub struct JwtKeys {
    encoding: EncodingKey,
    decoding: DecodingKey,
}

impl JwtKeys {
    pub fn new(secret: &str) -> Result<Self> {
        if secret.len() < MIN_SECRET_BYTES {
            return Err(VoipError::Config(format!(
                "JWT_SECRET must have at least {MIN_SECRET_BYTES} characters"
            )));
        }
        let refused = |e| VoipError::Config(format!("JWT_SECRET refused: {e}"));
        Ok(Self {
            encoding: EncodingKey::from_secret(secret.as_bytes()).map_err(refused)?,
            decoding: DecodingKey::from_secret(secret.as_bytes()).map_err(refused)?,
        })
    }

    /// Issue a token valid for `ttl_secs`.
    pub fn issue(&self, subject: &str, role: Role, ttl_secs: u32) -> Result<String> {
        let now = Utc::now().timestamp();
        let claims = Claims {
            sub: subject.to_string(),
            role,
            iss: ISSUER.to_string(),
            iat: now,
            exp: now + i64::from(ttl_secs),
        };
        encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)
            .map_err(|e| VoipError::Internal(format!("token not signed: {e}")))
    }

    /// Check a token and return its content.
    pub fn verify(&self, token: &str) -> Result<Claims> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_issuer(&[ISSUER]);
        validation.set_required_spec_claims(&["exp", "iss", "sub"]);
        validation.leeway = 5;
        decode::<Claims>(token, &self.decoding, &validation)
            .map(|data| data.claims)
            .map_err(|_| VoipError::Auth("invalid or expired token".into()))
    }
}

/// Handlers that take [`Claims`] can only be reached with a valid token.
#[axum::async_trait]
impl FromRequestParts<AppState> for Claims {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> std::result::Result<Self, ApiError> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| ApiError::unauthenticated("a bearer token is required"))?;
        let (scheme, token) = header.split_once(' ').unwrap_or_default();
        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(ApiError::unauthenticated("a bearer token is required"));
        }
        Ok(state.jwt.verify(token.trim())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn issued_tokens_are_accepted() {
        let keys = JwtKeys::new(SECRET).unwrap();
        let claims = keys
            .verify(&keys.issue("alice", Role::Agent, 60).unwrap())
            .unwrap();
        assert_eq!(claims.sub, "alice");
        assert_eq!(claims.role, Role::Agent);
    }

    #[test]
    fn forged_expired_and_unsigned_tokens_are_refused() {
        let keys = JwtKeys::new(SECRET).unwrap();
        let forged = JwtKeys::new("ffffffffffffffffffffffffffffffff")
            .unwrap()
            .issue("alice", Role::Admin, 60)
            .unwrap();
        assert!(keys.verify(&forged).is_err());

        let expired = Claims {
            sub: "alice".into(),
            role: Role::Admin,
            iss: ISSUER.into(),
            iat: 0,
            exp: Utc::now().timestamp() - 60,
        };
        let expired = encode(&Header::default(), &expired, &keys.encoding).unwrap();
        assert!(keys.verify(&expired).is_err());

        // {"alg":"none"} with the claims of an administrator.
        let valid = keys.issue("alice", Role::Admin, 60).unwrap();
        let payload = valid.split('.').nth(1).unwrap();
        assert!(keys
            .verify(&format!("eyJhbGciOiJub25lIn0.{payload}."))
            .is_err());
    }
}
