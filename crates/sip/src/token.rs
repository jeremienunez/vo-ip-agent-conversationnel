//! Random identifiers.

use rand::RngCore;

/// `bytes` random bytes in hexadecimal. Tags and branches must not be
/// guessable: they are what proves that a message belongs to a call.
pub fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    hex(&buffer)
}

/// Lowercase hexadecimal form.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}
