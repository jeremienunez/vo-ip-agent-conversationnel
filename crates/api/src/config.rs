//! Settings of the REST API.

use std::net::SocketAddr;
use std::time::Duration;

use voip_common::{Env, Result, ServiceToken, VoipError};

use crate::auth::JwtKeys;

/// Everything the API reads from its environment.
pub struct ApiConfig {
    pub bind_addr: SocketAddr,
    /// gRPC address of the signalling service.
    pub signalling_url: String,
    /// Secret sent to the signalling service.
    pub signalling_token: Option<ServiceToken>,
    pub jwt: JwtKeys,
    /// Digest realm of the devices created through the API. It must be the
    /// `SIP_DOMAIN` of the signalling service.
    pub sip_domain: String,
    /// What a client is given to send a request and get the answer.
    pub request_timeout: Duration,
}

impl ApiConfig {
    /// Read the settings from environment variables.
    pub fn from_env(env: &Env) -> Result<Self> {
        Ok(Self {
            bind_addr: env.parse_or("API_BIND_ADDR", SocketAddr::from(([127, 0, 0, 1], 3000)))?,
            signalling_url: env
                .get("SIGNALLING_GRPC_URL")
                .unwrap_or_else(|| "http://127.0.0.1:50051".to_string()),
            signalling_token: ServiceToken::from_env(env)?,
            jwt: Self::jwt_from_env(env)?,
            sip_domain: env
                .get("SIP_DOMAIN")
                .map(|domain| domain.to_ascii_lowercase())
                .unwrap_or_else(|| "127.0.0.1".to_string()),
            request_timeout: Self::request_timeout(env)?,
        })
    }

    fn request_timeout(env: &Env) -> Result<Duration> {
        let seconds = env.parse_or("API_REQUEST_TIMEOUT_SECS", 30)?;
        if seconds == 0 {
            return Err(VoipError::Config(
                "API_REQUEST_TIMEOUT_SECS must not be zero".into(),
            ));
        }
        Ok(Duration::from_secs(seconds))
    }

    /// Key that signs and checks the access tokens.
    pub fn jwt_from_env(env: &Env) -> Result<JwtKeys> {
        let secret = env.get("JWT_SECRET").ok_or_else(|| {
            VoipError::Config(
                "JWT_SECRET is required; generate one with `openssl rand -hex 32`".into(),
            )
        })?;
        JwtKeys::new(&secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strong_jwt_secret_is_mandatory() {
        let missing = Env::from_pairs::<&str, &str>([]);
        assert!(ApiConfig::from_env(&missing).is_err());
        let weak = Env::from_pairs([("JWT_SECRET", "changeme")]);
        assert!(ApiConfig::from_env(&weak).is_err());
        let strong = "0123456789abcdef0123456789abcdef";
        let config = ApiConfig::from_env(&Env::from_pairs([("JWT_SECRET", strong)])).unwrap();
        assert!(config.bind_addr.ip().is_loopback());
    }

    #[test]
    fn clients_need_some_time() {
        let secret = ("JWT_SECRET", "0123456789abcdef0123456789abcdef");
        let none = Env::from_pairs([secret, ("API_REQUEST_TIMEOUT_SECS", "0")]);
        assert!(ApiConfig::from_env(&none).is_err());
    }
}
