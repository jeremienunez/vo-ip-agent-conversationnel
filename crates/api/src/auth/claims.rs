use std::str::FromStr;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use serde::{Deserialize, Serialize};

use voip_common::VoipError;

use crate::error::ApiError;
use crate::AppState;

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

    fn from_str(value: &str) -> Result<Self, VoipError> {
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
    /// Who issued the token.
    pub iss: String,
    /// When it was issued, and when it expires (seconds since 1970).
    pub iat: i64,
    pub exp: i64,
}

impl Claims {
    /// Fail unless the token belongs to an administrator.
    pub fn require_admin(&self) -> Result<(), ApiError> {
        match self.role {
            Role::Admin => Ok(()),
            Role::Agent => Err(ApiError::forbidden("administrator role required")),
        }
    }

    /// Fail unless the bearer may act on a call between `parties`.
    pub fn require_party(&self, parties: &[&str]) -> Result<(), ApiError> {
        if self.role == Role::Admin || parties.contains(&self.sub.as_str()) {
            Ok(())
        } else {
            Err(ApiError::forbidden(
                "this call belongs to other subscribers",
            ))
        }
    }
}

/// Handlers that take [`Claims`] can only be reached with a valid token.
#[axum::async_trait]
impl FromRequestParts<AppState> for Claims {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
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
