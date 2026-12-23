use aes::cipher::{InnerIvInit, KeyInit, StreamCipher, StreamCipherCoreWrapper};
use aes::Aes128;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ctr::flavors::Ctr128BE;
use ctr::CtrCore;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;

pub(super) type Authenticator = Hmac<Sha1>;

const KEY: usize = 16;
const SALT: usize = 14;

/// Protection of the packets. The number is the size of the signature of the
/// audio packets, in bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suite {
    AesCm128HmacSha1_80,
    AesCm128HmacSha1_32,
}

impl Suite {
    /// By order of preference.
    pub const ALL: [Self; 2] = [Self::AesCm128HmacSha1_80, Self::AesCm128HmacSha1_32];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AesCm128HmacSha1_80 => "AES_CM_128_HMAC_SHA1_80",
            Self::AesCm128HmacSha1_32 => "AES_CM_128_HMAC_SHA1_32",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|suite| suite.as_str() == name)
    }

    /// Size of the signature of an audio packet, in bytes.
    pub(super) const fn tag(self) -> usize {
        match self {
            Self::AesCm128HmacSha1_80 => 10,
            Self::AesCm128HmacSha1_32 => 4,
        }
    }
}

/// Master key and master salt, exchanged in the session description. `Debug`
/// is not derived, to keep them out of the logs.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyMaterial {
    key: [u8; KEY],
    salt: [u8; SALT],
}

impl KeyMaterial {
    pub fn random() -> Self {
        let mut material = Self {
            key: [0; KEY],
            salt: [0; SALT],
        };
        rand::rngs::OsRng.fill_bytes(&mut material.key);
        rand::rngs::OsRng.fill_bytes(&mut material.salt);
        material
    }

    /// Read the key followed by the salt.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (key, salt) = bytes.split_first_chunk()?;
        Some(Self {
            key: *key,
            salt: salt.try_into().ok()?,
        })
    }

    pub fn from_base64(text: &str) -> Option<Self> {
        Self::from_bytes(&STANDARD.decode(text).ok()?)
    }

    pub fn to_base64(&self) -> String {
        STANDARD.encode([&self.key[..], &self.salt].concat())
    }

    /// Derive one of the session keys (RFC 3711 §4.3).
    fn derive<const N: usize>(&self, label: u8) -> [u8; N] {
        let mut iv = [0; 16];
        iv[..SALT].copy_from_slice(&self.salt);
        iv[7] ^= label;
        let mut derived = [0; N];
        apply_keystream(&Aes128::new(&self.key.into()), iv, &mut derived);
        derived
    }
}

/// Keys of one kind of packets.
pub(super) struct SessionKeys {
    cipher: Aes128,
    salt: [u8; SALT],
    authenticator: Authenticator,
}

impl SessionKeys {
    pub fn for_audio(master: &KeyMaterial) -> Self {
        Self::derive(master, 0)
    }

    pub fn for_reports(master: &KeyMaterial) -> Self {
        Self::derive(master, 3)
    }

    fn derive(master: &KeyMaterial, first_label: u8) -> Self {
        let authentication = padded(master.derive(first_label + 1));
        Self {
            cipher: Aes128::new(&master.derive(first_label).into()),
            salt: master.derive(first_label + 2),
            authenticator: <Authenticator as KeyInit>::new(&authentication.into()),
        }
    }

    /// Encrypt or decrypt `data`, part of the packet number `index` of `ssrc`
    /// (RFC 3711 §4.1.1).
    pub fn apply(&self, ssrc: u32, index: u64, data: &mut [u8]) {
        let mut iv = [0; 16];
        iv[..SALT].copy_from_slice(&self.salt);
        for (byte, value) in iv[4..8].iter_mut().zip(ssrc.to_be_bytes()) {
            *byte ^= value;
        }
        for (byte, value) in iv[8..14].iter_mut().zip(&index.to_be_bytes()[2..]) {
            *byte ^= value;
        }
        apply_keystream(&self.cipher, iv, data);
    }

    /// Signature of the concatenation of `parts`.
    pub fn sign(&self, parts: [&[u8]; 2]) -> [u8; 20] {
        self.authenticator_of(parts).finalize().into_bytes().into()
    }

    /// Check a signature, in a time that does not depend on its content.
    pub fn verify(&self, parts: [&[u8]; 2], signature: &[u8]) -> bool {
        self.authenticator_of(parts)
            .verify_truncated_left(signature)
            .is_ok()
    }

    fn authenticator_of(&self, parts: [&[u8]; 2]) -> Authenticator {
        let mut authenticator = self.authenticator.clone();
        for part in parts {
            authenticator.update(part);
        }
        authenticator
    }
}

/// HMAC completes a short key with zeros (RFC 2104 §2).
fn padded(key: [u8; 20]) -> [u8; 64] {
    let mut block = [0; 64];
    block[..20].copy_from_slice(&key);
    block
}

fn apply_keystream(cipher: &Aes128, iv: [u8; 16], data: &mut [u8]) {
    let core = CtrCore::<Aes128, Ctr128BE>::inner_iv_init(cipher.clone(), &iv.into());
    StreamCipherCoreWrapper::from_core(core).apply_keystream(data);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    /// RFC 3711 appendix B.3.
    #[test]
    fn session_keys_match_the_vectors_of_the_rfc() {
        let master = bytes("E1F97A0D3E018BE0D64FA32C06DE41390EC675AD498AFEEBB6960B3AABE6");
        let master = KeyMaterial::from_bytes(&master).unwrap();
        assert_eq!(
            master.derive::<16>(0).to_vec(),
            bytes("C61E7A93744F39EE10734AFE3FF7A087")
        );
        assert_eq!(
            master.derive::<14>(2).to_vec(),
            bytes("30CBBC08863D8C85D49DB34A9AE1")
        );
        assert_eq!(
            master.derive::<20>(1).to_vec(),
            bytes("CEBE321F6FF7716B6FD4AB49AF256A156D38BAA4")
        );
    }

    /// RFC 3711 appendix B.2.
    #[test]
    fn the_keystream_matches_the_vectors_of_the_rfc() {
        let key: [u8; 16] = bytes("2B7E151628AED2A6ABF7158809CF4F3C")
            .try_into()
            .unwrap();
        let iv = bytes("F0F1F2F3F4F5F6F7F8F9FAFBFCFD0000");
        let mut stream = [0; 48];
        apply_keystream(
            &Aes128::new(&key.into()),
            iv.try_into().unwrap(),
            &mut stream,
        );
        assert_eq!(
            stream.to_vec(),
            bytes(
                "E03EAD0935C95E80E166B16DD92B4EB4\
                 D23513162B02D0F72A43A2FE4A5F97AB\
                 41E95B3BB0A2E8DD477901E4FCA894C0"
            )
        );
    }

    #[test]
    fn keys_are_random_and_survive_the_description() {
        let key = KeyMaterial::random();
        assert!(key != KeyMaterial::random());
        assert!(KeyMaterial::from_base64(&key.to_base64()) == Some(key));
        assert!(KeyMaterial::from_base64("c2hvcnQ=").is_none());
        assert!(KeyMaterial::from_base64("not base64").is_none());
    }
}
