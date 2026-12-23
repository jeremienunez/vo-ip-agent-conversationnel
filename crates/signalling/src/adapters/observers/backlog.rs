use std::future::Future;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::warn;

/// Queue between the calls, which cannot wait, and a backend that can be slow.
/// A task empties it in order.
pub struct Backlog<T> {
    /// `None` once closed.
    queue: Mutex<Option<mpsc::UnboundedSender<T>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

impl<T: Send + 'static> Backlog<T> {
    /// `write` receives the items, and returns when there are no more.
    pub fn new<F>(write: impl FnOnce(mpsc::UnboundedReceiver<T>) -> F) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (queue, items) = mpsc::unbounded_channel();
        Self {
            queue: Mutex::new(Some(queue)),
            writer: Mutex::new(Some(tokio::spawn(write(items)))),
        }
    }

    pub fn push(&self, item: T) {
        if let Some(queue) = self.queue.lock().as_ref() {
            let _ = queue.send(item);
        }
    }

    /// Accept nothing more, and wait until everything is written, at most
    /// `limit`.
    pub async fn finish(&self, limit: Duration) {
        self.queue.lock().take();
        let writer = self.writer.lock().take();
        if let Some(mut writer) = writer {
            if tokio::time::timeout(limit, &mut writer).await.is_err() {
                warn!("events or call records were lost: the backend is too slow");
                writer.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test]
    async fn everything_is_written_in_order_before_the_end() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&written);
        let backlog = Backlog::new(|mut items| async move {
            while let Some(item) = items.recv().await {
                tokio::time::sleep(Duration::from_millis(1)).await;
                sink.lock().push(item);
            }
        });
        for item in 0..20 {
            backlog.push(item);
        }
        backlog.finish(Duration::from_secs(5)).await;
        backlog.push(20);
        assert_eq!(*written.lock(), (0..20).collect::<Vec<_>>());
    }
}
