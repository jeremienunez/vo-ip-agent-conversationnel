//! Secret shared by the services of the platform, sent with each gRPC call.

use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::{Request, Status};

use crate::env::Env;
use crate::errors::{Result, VoipError};

/// Variable that holds the secret, the same for every service.
pub const VARIABLE: &str = "INTERNAL_GRPC_TOKEN";

const HEADER: &str = "authorization";
const MIN_LENGTH: usize = 32;

/// The secret, ready to be written in a header. Its `Debug` output hides it.
#[derive(Clone, Debug)]
pub struct ServiceToken(MetadataValue<Ascii>);

impl ServiceToken {
    /// Read the secret. The error never contains it.
    pub fn from_env(env: &Env) -> Result<Option<Self>> {
        env.get(VARIABLE)
            .map(|secret| Self::new(&secret))
            .transpose()
    }

    pub fn new(secret: &str) -> Result<Self> {
        if secret.len() < MIN_LENGTH || !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(VoipError::Config(format!(
                "{VARIABLE} must have at least {MIN_LENGTH} characters, without spaces or \
                 accents; generate one with `openssl rand -hex 32`"
            )));
        }
        let mut header: MetadataValue<Ascii> = format!("Bearer {secret}")
            .parse()
            .map_err(|_| VoipError::Config(format!("{VARIABLE} cannot be sent in a header")))?;
        header.set_sensitive(true);
        Ok(Self(header))
    }

    fn matches(&self, received: &MetadataValue<Ascii>) -> bool {
        same_bytes(self.0.as_encoded_bytes(), received.as_encoded_bytes())
    }
}

/// Client side: adds the secret, when there is one, to each call.
#[derive(Clone, Debug)]
pub struct SendToken(pub Option<ServiceToken>);

impl Interceptor for SendToken {
    fn call(&mut self, mut request: Request<()>) -> std::result::Result<Request<()>, Status> {
        if let Some(token) = &self.0 {
            request.metadata_mut().insert(HEADER, token.0.clone());
        }
        Ok(request)
    }
}

/// Server side: refuses the calls without the secret, when there is one.
#[derive(Clone, Debug)]
pub struct RequireToken(pub Option<ServiceToken>);

impl Interceptor for RequireToken {
    fn call(&mut self, request: Request<()>) -> std::result::Result<Request<()>, Status> {
        let Some(token) = &self.0 else {
            return Ok(request);
        };
        match request.metadata().get(HEADER) {
            Some(received) if token.matches(received) => Ok(request),
            Some(_) => Err(Status::unauthenticated("the service token is wrong")),
            None => Err(Status::unauthenticated("a service token is required")),
        }
    }
}

/// Compare without stopping at the first difference, so that the answer time
/// does not tell how much of a guess is right.
fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use tonic::Code;

    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "0123456789abcdef0123456789abcdeX";

    fn exchange(sent: Option<&str>, required: Option<&str>) -> std::result::Result<(), Code> {
        let token = |secret: &str| ServiceToken::new(secret).unwrap();
        let request = SendToken(sent.map(token))
            .call(Request::new(()))
            .map_err(|status| status.code())?;
        RequireToken(required.map(token))
            .call(request)
            .map(drop)
            .map_err(|status| status.code())
    }

    #[test]
    fn only_the_same_secret_goes_through() {
        assert!(exchange(Some(SECRET), Some(SECRET)).is_ok());
        for sent in [None, Some(OTHER)] {
            assert_eq!(exchange(sent, Some(SECRET)), Err(Code::Unauthenticated));
        }
    }

    #[test]
    fn without_a_secret_nothing_is_required() {
        assert!(exchange(None, None).is_ok());
        assert!(exchange(Some(SECRET), None).is_ok());
    }

    #[test]
    fn weak_secrets_are_refused_and_never_shown() {
        for weak in ["changeme", "0123456789abcdef 0123456789abcdef"] {
            let env = Env::from_pairs([(VARIABLE, weak)]);
            let error = ServiceToken::from_env(&env).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
            assert!(!error.contains(weak), "{error}");
        }
        let shown = format!("{:?}", ServiceToken::new(SECRET).unwrap());
        assert!(!shown.contains(SECRET), "{shown}");
    }
}
