use tokio::sync::broadcast;

use voip_core::ports::{Notice, Observer};

/// Notices kept for a slow client before it starts losing some.
const BACKLOG: usize = 1024;

/// Repeats what happens to whoever listens.
pub struct Broadcast(broadcast::Sender<Notice>);

impl Broadcast {
    /// Follow what happens from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Notice> {
        self.0.subscribe()
    }
}

impl Default for Broadcast {
    fn default() -> Self {
        Self(broadcast::channel(BACKLOG).0)
    }
}

impl Observer for Broadcast {
    fn notify(&self, notice: &Notice) {
        // Fails when nobody listens, which is fine.
        let _ = self.0.send(notice.clone());
    }
}
