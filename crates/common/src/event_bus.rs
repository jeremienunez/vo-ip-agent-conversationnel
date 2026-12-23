//! Events published on NATS for the rest of the platform.

use async_nats::{Client, ConnectOptions, ServerAddr, Subscriber};
use percent_encoding::percent_decode_str;
use prost::Message;
use tracing::{debug, info};

use crate::errors::{Result, VoipError};
use crate::proto::common::Event;

/// Subjects of the events.
pub mod subjects {
    pub const CALL_STARTED: &str = "voip.call.started";
    pub const CALL_ANSWERED: &str = "voip.call.answered";
    pub const CALL_HELD: &str = "voip.call.held";
    pub const CALL_RESUMED: &str = "voip.call.resumed";
    pub const CALL_TRANSFERRED: &str = "voip.call.transferred";
    pub const CALL_ENDED: &str = "voip.call.ended";
    pub const CALL_FAILED: &str = "voip.call.failed";
    pub const REGISTRATION_SUCCESS: &str = "voip.registration.success";
    pub const REGISTRATION_EXPIRED: &str = "voip.registration.expired";
}

/// Connection to NATS. Cheap to clone.
#[derive(Clone)]
pub struct EventBus {
    client: Client,
}

impl EventBus {
    /// Connect to a NATS server. `url` can carry credentials
    /// (`nats://user:password@host:4222`).
    pub async fn connect(url: &str) -> Result<Self> {
        let server: ServerAddr = url
            .parse()
            .map_err(|_| VoipError::Config("NATS_URL is not a valid address".into()))?;
        // The client does not use the credentials of the URL by itself.
        let decode = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
        let options = match (server.username(), server.password()) {
            (Some(user), Some(password)) => {
                ConnectOptions::with_user_and_password(decode(user), decode(password))
            }
            (Some(token), None) => ConnectOptions::with_token(decode(token)),
            _ => ConnectOptions::new(),
        };
        let client = options.connect(server).await.map_err(nats_error)?;

        // The URL may embed credentials, so only the server name is logged.
        info!(server = %client.server_info().server_name, "connected to NATS");
        Ok(Self { client })
    }

    /// Publish an event, encoded in protobuf.
    pub async fn publish(&self, subject: &str, event: &Event) -> Result<()> {
        self.client
            .publish(subject.to_string(), event.encode_to_vec().into())
            .await
            .map_err(nats_error)?;
        debug!(subject, correlation_id = %event.correlation_id, "event published");
        Ok(())
    }

    /// Receive the messages of a subject. `*` and `>` are wildcards.
    pub async fn subscribe(&self, subject: &str) -> Result<Subscriber> {
        let subject = subject.to_string();
        self.client.subscribe(subject).await.map_err(nats_error)
    }

    /// Whether the connection is currently up. It is re-established in the
    /// background after a loss.
    pub fn is_connected(&self) -> bool {
        self.client.connection_state() == async_nats::connection::State::Connected
    }

    /// Wait until everything published so far has left.
    pub async fn flush(&self) -> Result<()> {
        self.client.flush().await.map_err(nats_error)
    }
}

fn nats_error(error: impl std::error::Error + Send + Sync + 'static) -> VoipError {
    VoipError::Nats(Box::new(error))
}
