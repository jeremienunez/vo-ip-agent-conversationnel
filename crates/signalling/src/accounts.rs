//! Where the credentials of the subscribers come from.

use std::collections::HashMap;

use async_trait::async_trait;
use rvoip_sip::{CredentialAuthError, DigestAlgorithm, DigestSecret, DigestSecretProvider};
use tracing::error;

use voip_common::{digest, Result, Storage};

/// Accounts declared in the configuration, then those of the database.
pub struct Accounts {
    realm: String,
    /// Username to HA1.
    fixed: HashMap<String, String>,
    storage: Option<Storage>,
}

impl Accounts {
    pub fn new(realm: &str, fixed: &[(String, String)], storage: Option<Storage>) -> Self {
        Self {
            realm: realm.to_string(),
            fixed: fixed
                .iter()
                .map(|(user, password)| (user.clone(), digest::ha1(user, realm, password)))
                .collect(),
            storage,
        }
    }

    /// Whether `username` is a subscriber of this server.
    pub async fn exists(&self, username: &str) -> Result<bool> {
        Ok(self.ha1(username).await?.is_some())
    }

    async fn ha1(&self, username: &str) -> Result<Option<String>> {
        if let Some(ha1) = self.fixed.get(username) {
            return Ok(Some(ha1.clone()));
        }
        match &self.storage {
            Some(storage) => storage.find_device_ha1(username, &self.realm).await,
            None => Ok(None),
        }
    }
}

#[async_trait]
impl DigestSecretProvider for Accounts {
    async fn lookup_digest_secret(
        &self,
        username: &str,
        realm: &str,
        algorithm: DigestAlgorithm,
    ) -> std::result::Result<Option<DigestSecret>, CredentialAuthError> {
        // Secrets are stored as MD5 HA1 for one realm: they are meaningless
        // for any other combination.
        if algorithm != DigestAlgorithm::MD5 || realm != self.realm {
            return Ok(None);
        }
        match self.ha1(username).await {
            Ok(ha1) => Ok(ha1.map(DigestSecret::Ha1)),
            Err(error) => {
                error!(%error, "credential lookup failed");
                Err(CredentialAuthError::Unavailable("account store".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> Accounts {
        Accounts::new("pbx", &[("alice".into(), "secret".into())], None)
    }

    #[tokio::test]
    async fn only_declared_accounts_exist() {
        assert!(accounts().exists("alice").await.unwrap());
        assert!(!accounts().exists("mallory").await.unwrap());
    }

    #[tokio::test]
    async fn secrets_are_bound_to_realm_and_algorithm() {
        let accounts = accounts();
        let lookup = |realm: &'static str, algorithm| {
            let accounts = &accounts;
            async move {
                accounts
                    .lookup_digest_secret("alice", realm, algorithm)
                    .await
                    .unwrap()
                    .is_some()
            }
        };
        assert!(lookup("pbx", DigestAlgorithm::MD5).await);
        assert!(!lookup("other", DigestAlgorithm::MD5).await);
        assert!(!lookup("pbx", DigestAlgorithm::SHA256).await);
    }
}
