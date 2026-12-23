//! What a phone sends to the other one during the call, such as the keys
//! pressed.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::debug;

use crate::ports::{LineId, PhoneLines};

/// Time left to the phone to acknowledge a message.
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(2);
/// Messages that may wait for a slow phone.
const MAX_WAITING: usize = 32;

struct Message {
    line: LineId,
    content_type: String,
    body: Vec<u8>,
}

/// Passes messages on to one side of a call, each after the previous one: the
/// keys must arrive in order. The call goes on meanwhile, since a phone that
/// disappeared must not delay the end of it.
pub(super) struct Messages(mpsc::Sender<Message>);

impl Messages {
    pub fn new(lines: Arc<dyn PhoneLines>) -> Self {
        let (messages, mut waiting) = mpsc::channel::<Message>(MAX_WAITING);
        tokio::spawn(async move {
            while let Some(message) = waiting.recv().await {
                let sent = lines.send_info(&message.line, &message.content_type, message.body);
                let _ = timeout(MESSAGE_TIMEOUT, sent).await;
            }
        });
        Self(messages)
    }

    pub fn pass_on(&self, line: LineId, content_type: String, body: Vec<u8>) {
        let message = Message {
            line,
            content_type,
            body,
        };
        if self.0.try_send(message).is_err() {
            debug!("too many messages for a phone, one is dropped");
        }
    }
}
