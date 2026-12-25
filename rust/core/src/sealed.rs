//! Secrets stored encrypted, each with a key of its own derived from the server's. Mirrors
//! `EncryptedSecretStore` in `packages/adapters/src/secrets/secrets.ts`.

use std::sync::{Arc, Mutex};

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use indexmap::IndexMap;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::failure::Failure;
use crate::locks::hold;
use crate::secrets::Secret;

/// Node reads base64 with or without its padding.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);
const VERSION: &str = "v2:";
const SALT: usize = 16;
const IV: usize = 12;
const TAG: usize = 16;
/// A derivation takes 16 MiB and tens of milliseconds of a processor, so a list that opens many
/// secrets may not start them all at once.
const DERIVING: usize = 4;
/// Keys kept for recent reads. Each opens only its own record.
const KEPT: usize = 1000;

type Key = Zeroizing<[u8; 32]>;

pub struct Sealer {
    secret: Secret,
    turns: Semaphore,
    derived: Mutex<IndexMap<[u8; SALT], Key>>,
}

fn malformed() -> Failure {
    Failure::new("Encrypted secret is malformed")
}

fn unopened() -> Failure {
    Failure::new("Unsupported state or unable to authenticate data")
}

fn derive(secret: &str, salt: &[u8]) -> Result<Key, Failure> {
    let failed = |error: &dyn std::fmt::Display| Failure::new(error.to_string());
    let params = scrypt::Params::new(14, 8, 1).map_err(|error| failed(&error))?;
    let mut key = Key::default();
    scrypt::scrypt(secret.as_bytes(), salt, &params, key.as_mut_slice())
        .map_err(|error| failed(&error))?;
    Ok(key)
}

fn cipher(key: &Key) -> Result<LessSafeKey, Failure> {
    UnboundKey::new(&AES_256_GCM, key.as_slice())
        .map(LessSafeKey::new)
        .map_err(|_| Failure::new("Invalid key length"))
}

/// Opens what is stored as its nonce, its tag and then the text.
fn open(key: &Key, stored: &[u8], record: &[u8]) -> Result<String, Failure> {
    let (iv, rest) = stored.split_at_checked(IV).ok_or_else(malformed)?;
    let (tag, sealed) = rest.split_at_checked(TAG).ok_or_else(malformed)?;
    let nonce = Nonce::try_assume_unique_for_key(iv).map_err(|_| malformed())?;
    let mut text = Zeroizing::new([sealed, tag].concat());
    let opened = cipher(key)?
        .open_in_place(nonce, Aad::from(record), &mut text)
        .map_err(|_| unopened())?;
    Ok(String::from_utf8_lossy(opened).into_owned())
}

impl Sealer {
    pub fn new(secret: Secret) -> Self {
        Self {
            secret,
            turns: Semaphore::new(DERIVING),
            derived: Mutex::default(),
        }
    }

    /// A key used before, which becomes the last to be forgotten.
    fn known(&self, salt: &[u8; SALT]) -> Option<Key> {
        let mut derived = hold(&self.derived);
        let key = derived.shift_remove(salt)?;
        derived.insert(*salt, key.clone());
        Some(key)
    }

    async fn key(self: &Arc<Self>, salt: [u8; SALT]) -> Result<Key, Failure> {
        if let Some(key) = self.known(&salt) {
            return Ok(key);
        }
        let ended = |_| Failure::aborted();
        let _turn = self.turns.acquire().await.map_err(ended)?;
        let sealer = self.clone();
        let deriving = move || derive(sealer.secret.reveal(), &salt);
        let key = tokio::task::spawn_blocking(deriving)
            .await
            .map_err(|_| Failure::aborted())??;
        Ok(key)
    }

    fn keep(&self, salt: [u8; SALT], key: Key) {
        let mut derived = hold(&self.derived);
        derived.insert(salt, key);
        if derived.len() > KEPT {
            derived.shift_remove_index(0);
        }
    }

    /// Encrypts `text` so that it opens only as the record it was sealed for.
    pub async fn seal(self: &Arc<Self>, text: &str, record: &str) -> Result<String, Failure> {
        let mut random = [0; SALT + IV];
        getrandom::fill(&mut random).map_err(|error| Failure::new(error.to_string()))?;
        let (salt, iv) = random.split_at(SALT);
        let key = self.key(salt.try_into().map_err(|_| malformed())?).await?;
        let nonce = Nonce::try_assume_unique_for_key(iv).map_err(|_| malformed())?;
        let mut sealed = text.as_bytes().to_vec();
        let tag = cipher(&key)?
            .seal_in_place_separate_tag(nonce, Aad::from(record.as_bytes()), &mut sealed)
            .map_err(|_| Failure::new("The secret could not be encrypted"))?;
        let stored = [salt, iv, tag.as_ref(), &sealed].concat();
        Ok(format!("{VERSION}{}", BASE64.encode(stored)))
    }

    pub async fn open(self: &Arc<Self>, stored: &str, record: &str) -> Result<String, Failure> {
        let Some(sealed) = stored.strip_prefix(VERSION) else {
            return self.open_first(stored);
        };
        let sealed = BASE64.decode(sealed).map_err(|_| malformed())?;
        let (salt, rest) = sealed
            .split_first_chunk::<SALT>()
            .filter(|(_, rest)| rest.len() >= IV + TAG)
            .ok_or_else(malformed)?;
        let key = self.key(*salt).await?;
        self.keep(*salt, key.clone());
        open(&key, rest, record.as_bytes())
    }

    /// Opens what was stored before keys were derived and records checked, so that an upgrade
    /// strands nobody's credentials. Nothing is written this way.
    fn open_first(&self, stored: &str) -> Result<String, Failure> {
        let sealed = BASE64.decode(stored).map_err(|_| malformed())?;
        if sealed.len() < IV + TAG {
            return Err(malformed());
        }
        let key = Sha256::digest(self.secret.reveal().as_bytes());
        open(&Key::new(key.into()), &sealed, &[])
    }
}

/// Names a credential without keeping a second copy of it.
pub fn digest(credential: &str) -> String {
    hex::encode(Sha256::digest(credential.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealer() -> Arc<Sealer> {
        Arc::new(Sealer::new(Secret::new("fixture-key")))
    }

    #[tokio::test]
    async fn opens_only_as_the_record_it_was_sealed_for() {
        let sealer = sealer();
        let sealed = sealer.seal("a secret ✓", "record").await.unwrap();
        assert_eq!(sealer.open(&sealed, "record").await.unwrap(), "a secret ✓");
        assert_eq!(hold(&sealer.derived).len(), 1);
        assert_eq!(
            sealer.open(&sealed, "other").await.unwrap_err().message,
            unopened().message
        );
        for stored in ["", "v2:", "v2:AAAA", "v2:!"] {
            let error = sealer.open(stored, "record").await.unwrap_err();
            assert_eq!(error.message, malformed().message, "{stored}");
        }
    }

    /// Both were written by the TypeScript store.
    #[tokio::test]
    async fn opens_what_node_sealed() {
        let sealer = sealer();
        for stored in [NODE, NODE_FIRST] {
            assert_eq!(sealer.open(stored, "record").await.unwrap(), "from node ✓");
        }
    }

    const NODE: &str =
        "v2:mAPRyBc+jgpK4OTIEGv4Fl2zlmBQU1QK3A4WBFWipe4FiLSNYyGyzK3bUQQbF25+FUzkis2B0202";
    const NODE_FIRST: &str = "XbOWYFBTVArcDhYEkWk3vM41s0H5hRQjcGYcwnn31xEaW3KzhFjqpEo=";
}
