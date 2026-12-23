use std::path::PathBuf;

use tempfile::TempDir;

/// Self-signed certificate, deleted at the end of the test.
pub struct Certificate {
    directory: TempDir,
}

impl Certificate {
    pub fn self_signed() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let names = vec!["127.0.0.1".into(), crate::DOMAIN.into()];
        let certified = rcgen::generate_simple_self_signed(names).unwrap();
        let certificate = Self { directory };
        std::fs::write(certificate.path(), certified.cert.pem()).unwrap();
        std::fs::write(certificate.key(), certified.signing_key.serialize_pem()).unwrap();
        certificate
    }

    pub fn path(&self) -> PathBuf {
        self.directory.path().join("certificate.pem")
    }

    pub fn key(&self) -> PathBuf {
        self.directory.path().join("key.pem")
    }
}
