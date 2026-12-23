//! What a phone is told of the transfer it asked for.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::ports::{LineId, PhoneLines};

/// Time left to the phone to acknowledge a report.
const REPORT_TIMEOUT: Duration = Duration::from_secs(2);

/// Sends the reports of one transfer, each after the previous one: the phone
/// would otherwise take an old one for the outcome, or miss the outcome.
pub(super) struct Reports {
    statuses: mpsc::UnboundedSender<u16>,
    delivery: JoinHandle<()>,
}

impl Reports {
    pub fn to(lines: Arc<dyn PhoneLines>, line: LineId) -> Self {
        let (statuses, mut waiting) = mpsc::unbounded_channel();
        let delivery = tokio::spawn(async move {
            while let Some(status) = waiting.recv().await {
                let _ = timeout(REPORT_TIMEOUT, lines.report_transfer(&line, status)).await;
            }
        });
        Self { statuses, delivery }
    }

    /// Report `status`, without waiting for the phone.
    pub fn tell(&self, status: u16) {
        let _ = self.statuses.send(status);
    }

    /// Report the outcome, and wait until the phone knows.
    pub async fn finish(self, status: u16) {
        self.tell(status);
        drop(self.statuses);
        let _ = self.delivery.await;
    }
}
