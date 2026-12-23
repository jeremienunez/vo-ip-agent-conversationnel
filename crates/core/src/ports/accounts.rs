use async_trait::async_trait;
use thiserror::Error;

/// The accounts cannot be read at the moment.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("account store unavailable: {0}")]
pub struct AccountStoreError(pub String);

/// Knows the subscribers.
#[async_trait]
pub trait AccountStore: Send + Sync {
    /// Secret that proves the identity of `user`: the MD5 of
    /// `user:domain:password`. `None` when there is no such subscriber.
    async fn digest_secret(&self, user: &str) -> Result<Option<String>, AccountStoreError>;

    async fn exists(&self, user: &str) -> Result<bool, AccountStoreError> {
        Ok(self.digest_secret(user).await?.is_some())
    }
}
