//! Versioned content ciphertext: `rkz1:<space key id>:<base64url(iv | ciphertext | tag)>`.
//! Mirrors `encryption/content-crypto.ts`.
//!
//! AES-256-GCM with a fresh 96-bit IV per value. The additional data binds the table, column, row
//! id, the row's owner (thread, document or user) and the key's Space, so a value copied, or a row
//! moved, anywhere else fails authentication.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::{hkdf, hmac};
use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::{Map, Value};
use zeroize::Zeroizing;

pub const PREFIX: &str = "rkz1:";
/// JSON values keep the scalars queries filter on beside the sealed original.
pub const SEALED: &str = "$sealed";
pub(crate) const IV_BYTES: usize = 12;
pub(crate) const TAG_BYTES: usize = 16;
pub(crate) const KEY_BYTES: usize = 32;

/// `base64url`, written without padding and read with or without it.
pub(crate) const URL_SAFE: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The key of one Space. The bytes it was made from are not kept.
pub struct DataKey {
    /// The `space_keys` row id, which travels in every ciphertext.
    pub id: String,
    pub space_id: String,
    pub version: i32,
    cipher: LessSafeKey,
    search: hmac::Key,
}

impl std::fmt::Debug for DataKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "DataKey({})", self.id)
    }
}

/// Where a value is stored.
#[derive(Clone, Copy)]
pub struct Location<'a> {
    pub table: &'a str,
    pub column: &'a str,
    pub row_id: &'a str,
    /// The parent the row belongs to, so moving the row fails.
    pub owner: &'a str,
}

pub fn decryption_failure(message: &str) -> Failure {
    Failure::named("ContentDecryptionError", message)
}

fn undecryptable() -> Failure {
    decryption_failure("Encrypted content could not be decrypted")
}

struct Length(usize);

impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

pub(crate) fn derive(
    secret: &[u8],
    salt: &[u8],
    info: &[u8],
) -> Result<Zeroizing<[u8; KEY_BYTES]>, Failure> {
    let mut key = Zeroizing::new([0; KEY_BYTES]);
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(secret)
        .expand(&[info], Length(KEY_BYTES))
        .and_then(|material| material.fill(key.as_mut()))
        .map_err(|_| Failure::new("A key could not be derived"))?;
    Ok(key)
}

pub(crate) fn random<const LENGTH: usize>() -> Result<[u8; LENGTH], Failure> {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes)
        .map_err(|error| Failure::new(format!("the system gives no random numbers: {error}")))?;
    Ok(bytes)
}

pub(crate) fn cipher(key: &[u8]) -> Result<LessSafeKey, Failure> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| Failure::new("A content key must be 32 bytes"))
}

/// `iv | ciphertext | tag`.
pub(crate) fn seal(key: &LessSafeKey, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, Failure> {
    let iv = random::<IV_BYTES>()?;
    let mut sealed = Vec::with_capacity(IV_BYTES + plain.len() + TAG_BYTES);
    sealed.extend_from_slice(&iv);
    sealed.extend_from_slice(plain);
    let body = sealed.get_mut(IV_BYTES..).unwrap_or_default();
    let tag = key
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::from(aad), body)
        .map_err(|_| Failure::new("Content could not be encrypted"))?;
    sealed.extend_from_slice(tag.as_ref());
    Ok(sealed)
}

/// Opens `iv | ciphertext | tag`. Nothing says why it does not open.
pub(crate) fn open(key: &LessSafeKey, aad: &[u8], mut sealed: Vec<u8>) -> Option<Vec<u8>> {
    let iv: [u8; IV_BYTES] = sealed.get(..IV_BYTES)?.try_into().ok()?;
    let nonce = Nonce::assume_unique_for_key(iv);
    let length = key
        .open_within(nonce, Aad::from(aad), &mut sealed, IV_BYTES..)
        .ok()?
        .len();
    sealed.truncate(length);
    Some(sealed)
}

impl DataKey {
    pub fn new(id: String, space_id: String, version: i32, key: &[u8]) -> Result<Self, Failure> {
        let search = derive(key, b"", b"rakazo/search/v1")?;
        Ok(Self {
            cipher: cipher(key)?,
            search: hmac::Key::new(hmac::HMAC_SHA256, search.as_ref()),
            id,
            space_id,
            version,
        })
    }

    pub(crate) fn cipher(&self) -> &LessSafeKey {
        &self.cipher
    }

    pub(crate) fn search(&self) -> &hmac::Key {
        &self.search
    }

    fn bound_to(&self, at: &Location<'_>) -> Vec<u8> {
        let parts = [
            "rakazo/content/v1",
            at.table,
            at.column,
            at.row_id,
            at.owner,
            &self.space_id,
        ];
        parts.join("\0").into_bytes()
    }

    pub fn encrypt(&self, at: &Location<'_>, plain: &str) -> Result<String, Failure> {
        let sealed = seal(&self.cipher, &self.bound_to(at), plain.as_bytes())?;
        let mut text = format!("{PREFIX}{}:", self.id);
        URL_SAFE.encode_string(&sealed, &mut text);
        Ok(text)
    }

    pub fn decrypt(&self, at: &Location<'_>, value: &str) -> Result<String, Failure> {
        let (id, body) = split(value).ok_or_else(undecryptable)?;
        if id != self.id {
            return Err(decryption_failure("Encrypted content names another key"));
        }
        let sealed = URL_SAFE.decode(body).map_err(|_| undecryptable())?;
        let plain = open(&self.cipher, &self.bound_to(at), sealed).ok_or_else(undecryptable)?;
        Ok(String::from_utf8(plain)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
    }
}

fn split(value: &str) -> Option<(&str, &str)> {
    value
        .strip_prefix(PREFIX)?
        .split_once(':')
        .filter(|(id, _)| !id.is_empty())
}

/// The key a value is sealed under, when it is ciphertext.
pub fn key_id(value: &str) -> Option<&str> {
    split(value).map(|(id, _)| id)
}

fn sealed_text(value: &Value) -> Option<&str> {
    value
        .as_object()?
        .get(SEALED)?
        .as_str()
        .filter(|text| key_id(text).is_some())
}

/// The value as a list of what is sealed one by one: arrays by element, anything else whole.
fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        one => std::slice::from_ref(one),
    }
}

/// The keys a JSON column's sealed parts name.
pub fn json_key_ids(value: &Value) -> impl Iterator<Item = &str> {
    items(value)
        .iter()
        .filter_map(|item| key_id(sealed_text(item)?))
}

/// Seals a JSON column. Each sealed element keeps copies of the scalars under `plain_keys`, so
/// JSON filters still match; the sealed copy is the source of truth on read.
pub fn seal_json(
    value: &Value,
    plain_keys: &[&str],
    seal: impl Fn(&str) -> Result<String, Failure>,
) -> Result<Value, Failure> {
    let one = |item: &Value| {
        let mut sealed = Map::new();
        for key in plain_keys {
            if let Some(field) = item
                .get(key)
                .filter(|field| !field.is_array() && !field.is_object())
            {
                sealed.insert((*key).to_owned(), field.clone());
            }
        }
        sealed.insert(SEALED.to_owned(), seal(&js::json_text(item))?.into());
        Ok(Value::Object(sealed))
    };
    match value {
        Value::Array(items) => items.iter().map(one).collect(),
        item => one(item),
    }
}

/// Plain values pass through, so rows written before encryption stay readable.
pub fn open_json(
    value: Value,
    open: impl Fn(&str) -> Result<String, Failure>,
) -> Result<Value, Failure> {
    let one = |item: Value| match sealed_text(&item) {
        Some(text) => Ok(js::parse_json(&open(text)?)?),
        None => Ok(item),
    };
    match value {
        Value::Array(items) => items.into_iter().map(one).collect(),
        item => one(item),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_value_opens_only_where_it_was_sealed() {
        let key = |space: &str| DataKey::new("k".into(), space.into(), 1, &[7; 32]).unwrap();
        let at = Location {
            table: "messages",
            column: "blocks",
            row_id: "m1",
            owner: "t1",
        };
        let own = key("s1");
        let sealed = own.encrypt(&at, "héllo").unwrap();
        assert_ne!(sealed, own.encrypt(&at, "héllo").unwrap());
        assert_eq!(own.decrypt(&at, &sealed).unwrap(), "héllo");
        for moved in [
            Location {
                table: "events",
                ..at
            },
            Location {
                column: "toolHistory",
                ..at
            },
            Location { row_id: "m2", ..at },
            Location { owner: "t2", ..at },
        ] {
            assert!(own.decrypt(&moved, &sealed).is_err());
        }
        assert!(key("s2").decrypt(&at, &sealed).is_err());
        for broken in [
            "rkz1:k:",
            "rkz1:k:AAAA",
            "rkz1:other:AAAA",
            "rkz1::AAAA",
            "plain",
        ] {
            assert!(own.decrypt(&at, broken).is_err(), "{broken}");
        }
        let changed = format!("{}{}", &sealed[..20], sealed[20..].replace('A', "B")) + "AAAA";
        assert!(own.decrypt(&at, &changed).is_err());
    }

    #[test]
    fn sealed_json_keeps_only_the_scalars_that_queries_need() {
        let value = json!([{"kind": "text", "text": "secret", "status": {"a": 1}}, 5]);
        let sealed = seal_json(&value, &["kind", "status"], |text| {
            Ok(format!("rkz1:k:{text}"))
        })
        .unwrap();
        assert_eq!(
            sealed,
            json!([
                {"kind": "text", "$sealed": "rkz1:k:{\"kind\":\"text\",\"text\":\"secret\",\"status\":{\"a\":1}}"},
                {"$sealed": "rkz1:k:5"},
            ])
        );
        assert_eq!(json_key_ids(&sealed).collect::<Vec<_>>(), ["k", "k"]);
        let open = |text: &str| Ok(text["rkz1:k:".len()..].to_owned());
        assert_eq!(open_json(sealed, open).unwrap(), value);
        assert_eq!(open_json(json!({"a": 1}), open).unwrap(), json!({"a": 1}));
    }
}
