//! SIP Digest credential material (RFC 3261 §22.4, RFC 2617).

use md5::{Digest, Md5};

/// `HA1 = MD5(username:realm:password)` as lowercase hexadecimal.
///
/// Storing HA1 avoids keeping the clear-text password, but HA1 is sufficient
/// to authenticate on `realm`: protect it like a password.
pub fn ha1(username: &str, realm: &str, password: &str) -> String {
    let digest = Md5::digest(format!("{username}:{realm}:{password}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_rfc_2617_example() {
        assert_eq!(
            ha1("Mufasa", "testrealm@host.com", "Circle Of Life"),
            "939e7578ed9e3c518a452acee763bce9"
        );
    }
}
