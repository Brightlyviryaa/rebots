//! Stored files: a header naming the key, then AES-GCM segments of 64 KiB. Mirrors
//! `encryption/content-crypto.ts`.
//!
//! Each nonce is a random per-file prefix plus the segment counter, and the additional data binds
//! the header, Space, file id and whether the segment is the last, so reordering, truncation and
//! splicing between files all fail authentication. Both directions hold one segment at a time.

use std::sync::Arc;

use aws_lc_rs::aead::{Aad, Nonce};
use bytes::{Buf, BytesMut};
use rakazo_core::failure::Failure;

use super::crypto::{DataKey, IV_BYTES, TAG_BYTES, decryption_failure, random};
use super::keys::KeyRing;

const MAGIC: &[u8; 5] = b"RKZA\x01";
const CHUNK: usize = 64 * 1024;
const NONCE_PREFIX: usize = 8;
const MAX_KEY_ID: usize = 255;

pub fn is_sealed(head: &[u8]) -> bool {
    head.starts_with(MAGIC)
}

/// The key a file is sealed under, once enough of it is there to tell.
fn key_id(head: &[u8]) -> Option<String> {
    let rest = head.strip_prefix(MAGIC)?;
    let (length, rest) = rest.split_first()?;
    let id = rest.get(..usize::from(*length))?;
    Some(String::from_utf8_lossy(id).into_owned())
}

struct Segments {
    key: Arc<DataKey>,
    prefix: [u8; NONCE_PREFIX],
    /// What every segment is bound to; the last byte says whether it is the final one.
    bound: Vec<u8>,
    counter: Option<u32>,
}

impl Segments {
    fn new(key: Arc<DataKey>, header: &[u8], file_id: &str) -> Option<Self> {
        let bound = [
            header,
            b"\0",
            key.space_id.as_bytes(),
            b"\0",
            file_id.as_bytes(),
            b"\0\0",
        ]
        .concat();
        Some(Self {
            prefix: *header.last_chunk()?,
            bound,
            key,
            counter: Some(0),
        })
    }

    fn next(&mut self, last: bool) -> Result<Nonce, Failure> {
        let counter = self
            .counter
            .ok_or_else(|| Failure::new("The file is too large to encrypt"))?;
        self.counter = counter.checked_add(1);
        if let Some(flag) = self.bound.last_mut() {
            *flag = last.into();
        }
        let mut nonce = [0; IV_BYTES];
        let (start, end) = nonce.split_at_mut(NONCE_PREFIX);
        start.copy_from_slice(&self.prefix);
        end.copy_from_slice(&counter.to_be_bytes());
        Ok(Nonce::assume_unique_for_key(nonce))
    }
}

/// Encrypts a file as it arrives.
pub struct Sealer {
    segments: Segments,
    pending: BytesMut,
}

impl Sealer {
    /// Also gives the file's first bytes.
    pub fn new(key: Arc<DataKey>, file_id: &str) -> Result<(Self, Vec<u8>), Failure> {
        let length =
            u8::try_from(key.id.len()).map_err(|_| Failure::new("Space key id is too long"))?;
        let header = [
            &MAGIC[..],
            &[length],
            key.id.as_bytes(),
            &random::<NONCE_PREFIX>()?,
        ]
        .concat();
        let segments = Segments::new(key, &header, file_id)
            .ok_or_else(|| Failure::new("Space key id is too long"))?;
        let sealer = Self {
            segments,
            pending: BytesMut::new(),
        };
        Ok((sealer, header))
    }

    fn emit(&mut self, length: usize, last: bool, out: &mut Vec<u8>) -> Result<(), Failure> {
        let nonce = self.segments.next(last)?;
        let mut plain = self.pending.split_to(length);
        let tag = self
            .segments
            .key
            .cipher()
            .seal_in_place_separate_tag(nonce, Aad::from(&self.segments.bound), &mut plain)
            .map_err(|_| Failure::new("The file could not be encrypted"))?;
        out.extend_from_slice(&plain);
        out.extend_from_slice(tag.as_ref());
        Ok(())
    }

    /// Appends the segments that are complete to `out`.
    pub fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<(), Failure> {
        self.pending.extend_from_slice(chunk);
        while self.pending.len() >= CHUNK {
            self.emit(CHUNK, false, out)?;
        }
        Ok(())
    }

    /// The last segment is always shorter than a full one, possibly empty: a full one could not
    /// be told from a file that was cut there.
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<(), Failure> {
        self.emit(self.pending.len(), true, out)
    }
}

/// Decrypts a file as it arrives. Everything it gives is authentic, but only `finish` proves the
/// file is complete.
pub struct Opener {
    keys: KeyRing,
    space_id: String,
    file_id: String,
    segments: Option<Segments>,
    pending: BytesMut,
}

fn malformed() -> Failure {
    decryption_failure("Encrypted artifact header is malformed")
}

fn truncated() -> Failure {
    decryption_failure("Encrypted artifact is truncated")
}

impl Opener {
    /// Opens a file of this Space only, so one copied from another stays closed.
    pub fn new(keys: KeyRing, space_id: impl Into<String>, file_id: impl Into<String>) -> Self {
        Self {
            keys,
            space_id: space_id.into(),
            file_id: file_id.into(),
            segments: None,
            pending: BytesMut::new(),
        }
    }

    fn emit(&mut self, length: usize, last: bool, out: &mut Vec<u8>) -> Result<(), Failure> {
        let segments = self.segments.as_mut().ok_or_else(malformed)?;
        if length < TAG_BYTES {
            return Err(truncated());
        }
        let nonce = segments.next(last)?;
        let mut sealed = self.pending.split_to(length);
        let plain = segments
            .key
            .cipher()
            .open_in_place(nonce, Aad::from(&segments.bound), &mut sealed)
            .map_err(|_| decryption_failure("Encrypted artifact failed authentication"))?;
        out.extend_from_slice(plain);
        Ok(())
    }

    /// Reads the header once it is there. False means that more is needed.
    async fn start(&mut self) -> Result<bool, Failure> {
        let Some(id) = key_id(&self.pending) else {
            return if self.pending.len() > MAGIC.len() + MAX_KEY_ID + NONCE_PREFIX {
                Err(malformed())
            } else {
                Ok(false)
            };
        };
        let named = self.pending.get(MAGIC.len()).copied().unwrap_or_default();
        let length = MAGIC.len() + 1 + usize::from(named) + NONCE_PREFIX;
        let Some(header) = self.pending.get(..length).map(<[u8]>::to_vec) else {
            return Ok(false);
        };
        let key = self.keys.by_id(&id).await?;
        if key.space_id != self.space_id {
            let message = "Encrypted artifact belongs to another space";
            return Err(decryption_failure(message));
        }
        self.segments = Segments::new(key, &header, &self.file_id);
        self.pending.advance(length);
        Ok(true)
    }

    /// Appends what could be decrypted to `out`.
    pub async fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<(), Failure> {
        self.pending.extend_from_slice(chunk);
        if self.segments.is_none() && !self.start().await? {
            return Ok(());
        }
        // The rest could still be the last segment, so a full one waits for what follows it.
        while self.pending.len() > CHUNK + TAG_BYTES {
            self.emit(CHUNK + TAG_BYTES, false, out)?;
        }
        Ok(())
    }

    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<(), Failure> {
        if self.segments.is_none() {
            return Err(malformed());
        }
        if self.pending.len() >= CHUNK + TAG_BYTES {
            return Err(truncated());
        }
        self.emit(self.pending.len(), true, out)
    }
}
