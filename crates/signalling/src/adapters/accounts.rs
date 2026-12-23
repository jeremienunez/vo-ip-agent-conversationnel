//! Where the subscribers come from.

use std::collections::HashMap;

use async_trait::async_trait;

use voip_common::{digest, Storage};
use voip_core::ports::{AccountStore, AccountStoreError};

/// Accounts declared in the settings, then those of the database.
pub struct Accounts {
    /// Domain the secrets are bound to.
    realm: String,
    /// Secret by username.
    fixed: HashMap<String, String>,
    storage: Option<Storage>,
}

impl Accounts {
    /// `fixed` holds pairs of username and password.
    pub fn new(realm: &str, fixed: &[(String, String)], storage: Option<Storage>) -> Self {
        let secret = |(user, password): &(String, String)| {
            (user.clone(), digest::ha1(user, realm, password))
        };
        Self {
            realm: realm.to_string(),
            fixed: fixed.iter().map(secret).collect(),
            storage,
        }
    }
}

#[async_trait]
impl AccountStore for Accounts {
    async fn digest_secret(&self, user: &str) -> Result<Option<String>, AccountStoreError> {
        if let Some(secret) = self.fixed.get(user) {
            return Ok(Some(secret.clone()));
        }
        match &self.storage {
            Some(storage) => storage
                .find_device_ha1(user, &self.realm)
                .await
                .map_err(|error| AccountStoreError(error.to_string())),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_declared_accounts_exist() {
        let accounts = Accounts::new("pbx", &[("alice".into(), "secret".into())], None);
        assert_eq!(
            accounts.digest_secret("alice").await.unwrap(),
            Some(digest::ha1("alice", "pbx", "secret"))
        );
        assert!(accounts.exists("alice").await.unwrap());
        assert!(!accounts.exists("mallory").await.unwrap());
    }
}
