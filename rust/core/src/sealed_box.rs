//! Values sealed to a key that only one process holds: anyone may seal, only that process opens.
//! Mirrors `packages/core/src/node/sealed-box.ts`.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{PrivateKey, UnparsedPublicKey, X25519, agree};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::failure::Failure;
use crate::random;

/// Node reads base64 whose last character holds bits that say nothing.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);
const INFO: &[u8] = b"rakazo sealed box v1";
const TAG: usize = 16;
const IV: usize = 12;

/// The bytes of an X25519 public key, written as 43 characters.
fn point(key: &str) -> Option<Vec<u8>> {
    let point = (key.len() == 43 && !key.contains('=')).then(|| BASE64.decode(key).ok());
    point.flatten().filter(|point| point.len() == 32)
}

/// The key of one box, which the two public keys bind to its sender and its receiver.
fn cipher(
    own: &PrivateKey,
    other: &[u8],
    sender: &str,
    receiver: &str,
) -> Result<LessSafeKey, Unspecified> {
    let other = UnparsedPublicKey::new(&X25519, other);
    agree(own, other, Unspecified, |shared| {
        let salt = Salt::new(HKDF_SHA256, format!("{sender}.{receiver}").as_bytes());
        let extracted = salt.extract(shared);
        let key = extracted.expand(&[INFO], &AES_256_GCM)?;
        Ok(LessSafeKey::new(UnboundKey::from(key)))
    })
}

/// Seals a text so that only who holds the private half of `receiver` can read it.
pub fn seal(receiver: &str, text: &str) -> Result<String, Failure> {
    let failed = |_: Unspecified| Failure::new("Could not seal the value");
    let to = point(receiver).ok_or_else(|| Failure::new("Not an X25519 public key"))?;
    let own = PrivateKey::generate(&X25519).map_err(failed)?;
    let sender = BASE64.encode(own.compute_public_key().map_err(failed)?);
    let key = cipher(&own, &to, &sender, receiver).map_err(failed)?;
    let iv = random::bytes::<IV>()?;
    let mut body = text.as_bytes().to_vec();
    let nonce = Nonce::assume_unique_for_key(iv);
    let tag = key.seal_in_place_separate_tag(nonce, Aad::empty(), &mut body);
    let tag = tag.map_err(failed)?;
    let [iv, body, tag] = [&iv, body.as_slice(), tag.as_ref()].map(|part| BASE64.encode(part));
    Ok([sender, iv, body, tag].join("."))
}

/// A key pair whose private half never leaves this process. A restart loses it, and with it
/// anything sealed to it.
pub struct BoxKey {
    own: PrivateKey,
    pub public: String,
}

impl BoxKey {
    pub fn new() -> Result<Self, Failure> {
        let failed = |_: Unspecified| Failure::new("Could not make a key");
        let own = PrivateKey::generate(&X25519).map_err(failed)?;
        let public = BASE64.encode(own.compute_public_key().map_err(failed)?);
        Ok(Self { own, public })
    }

    /// The text, or nothing when it was not sealed to this key or was altered.
    pub fn open(&self, sealed: &str) -> Option<String> {
        let mut parts = sealed.split('.').filter(|part| !part.is_empty());
        let sender = parts.next()?;
        let [iv, mut body, tag] = [parts.next()?, parts.next()?, parts.next()?]
            .map(|part| BASE64.decode(part).unwrap_or_default());
        // Only a full tag: a shorter one would make a forged box far easier to pass.
        if sealed.split('.').count() != 4 || tag.len() != TAG {
            return None;
        }
        let nonce = Nonce::try_assume_unique_for_key(&iv).ok()?;
        let key = cipher(&self.own, &point(sender)?, sender, &self.public).ok()?;
        body.extend(tag);
        let text = key.open_in_place(nonce, Aad::empty(), &mut body).ok()?;
        Some(String::from_utf8_lossy(text).into_owned())
    }
}
