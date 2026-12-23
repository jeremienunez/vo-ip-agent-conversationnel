//! Encryption of the audio (RFC 3711), with AES-128 in counter mode and
//! HMAC-SHA1, the suite that every encrypted phone speaks.
//!
//! | File      | Role                                          |
//! |-----------|-----------------------------------------------|
//! | `keys`    | Keys of a stream, and those derived from them |
//! | `session` | Encrypt, check and decrypt the packets        |
//! | `replay`  | Refuse a packet received twice                |

mod keys;
mod replay;
mod session;

pub use keys::{KeyMaterial, Suite};
pub use session::{Protector, SrtpError, Unprotector};
