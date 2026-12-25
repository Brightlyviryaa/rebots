//! Who wraps the keys of Spaces. Mirrors the providers of `encryption/content-keys.ts`.

use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::aead::LessSafeKey;
use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use futures_util::future::BoxFuture;
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::secrets;
use zeroize::Zeroizing;

use super::crypto::{self, KEY_BYTES, URL_SAFE};

/// The master key derived from `ENCRYPTION_KEY`.
const DERIVED: &str = "env";

/// What a wrapped key is bound to.
#[derive(Clone, Copy)]
pub struct WrapContext<'a> {
    pub space_id: &'a str,
    pub version: i32,
}

pub struct WrappedKey {
    pub master_key_id: String,
    pub wrapped: String,
}

pub type KeyBytes = Zeroizing<Vec<u8>>;

/// Wraps and unwraps the keys of Spaces under a master key it never gives away.
pub trait KeyProvider: Send + Sync {
    /// The time a new Space's key may take to wrap, when that is a remote call.
    fn wrap_timeout(&self) -> Option<Duration> {
        None
    }

    /// The master key new wraps use. Older ones stay valid for unwrapping.
    fn active_key_id(&self) -> Result<String, Failure>;

    fn wrap<'a>(
        &'a self,
        key: &'a [u8],
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<WrappedKey, Failure>>;

    fn unwrap<'a>(
        &'a self,
        master_key_id: &'a str,
        wrapped: &'a str,
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<KeyBytes, Failure>>;
}

/// Master keys held in this process, the active one first.
pub struct LocalKeyProvider(Vec<(String, LessSafeKey)>);

/// `Buffer.from(text, "base64")`: both alphabets, other characters skipped, the first `=` ends it.
fn lenient_base64(text: &str) -> KeyBytes {
    let mut kept: Zeroizing<Vec<u8>> = Zeroizing::new(
        text.bytes()
            .take_while(|byte| *byte != b'=')
            .filter_map(|byte| match byte {
                b'-' => Some(b'+'),
                b'_' => Some(b'/'),
                b'+' | b'/' => Some(byte),
                _ => byte.is_ascii_alphanumeric().then_some(byte),
            })
            .collect(),
    );
    if kept.len() % 4 == 1 {
        kept.pop();
    }
    // The bits past the last whole byte are not part of the value.
    let spare = match kept.len() % 4 {
        2 => 0b1111,
        3 => 0b11,
        _ => 0,
    };
    if let Some(last) = kept.last_mut() {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let value = DIGITS.iter().position(|digit| digit == last).unwrap_or(0);
        *last = DIGITS.get(value & !spare).copied().unwrap_or(b'A');
    }
    Zeroizing::new(STANDARD_NO_PAD.decode(kept.as_slice()).unwrap_or_default())
}

fn key_material(text: &str) -> Result<KeyBytes, String> {
    let text = trim(text);
    let is_hex = text.len() == 2 * KEY_BYTES && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let key = if is_hex {
        Zeroizing::new(hex::decode(text).unwrap_or_default())
    } else {
        lenient_base64(text)
    };
    if key.len() == KEY_BYTES {
        Ok(key)
    } else {
        Err("Each master key must be 32 bytes as hex or base64".into())
    }
}

fn is_key_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id != DERIVED
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn bound_to(context: WrapContext<'_>) -> Vec<u8> {
    let WrapContext { space_id, version } = context;
    format!("rakazo/space-key/v1\0{space_id}\0{version}").into_bytes()
}

impl LocalKeyProvider {
    /// `ENCRYPTION_MASTER_KEYS="id:key,older-id:key"`: the first key wraps new data keys, the rest
    /// only unwrap. One derived from `ENCRYPTION_KEY` can always unwrap, so deployments that never
    /// set master keys keep working, and is the active one when none are set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let written = |failure: Failure| failure.message;
        let secret = secrets::encryption_key(env)?;
        let derived = crypto::derive(
            secret.reveal().as_bytes(),
            b"rakazo",
            b"rakazo/content-master-key/v1",
        )
        .map_err(written)?;
        let configured = Zeroizing::new(env("ENCRYPTION_MASTER_KEYS").unwrap_or_default());
        let mut keys: Vec<(String, LessSafeKey)> = Vec::new();
        for entry in configured
            .split(',')
            .map(trim)
            .filter(|entry| !entry.is_empty())
        {
            let (id, key) = entry
                .split_once(':')
                .filter(|(id, _)| is_key_id(id))
                .ok_or("ENCRYPTION_MASTER_KEYS entries must look like id:key")?;
            let cipher = crypto::cipher(&key_material(key)?).map_err(written)?;
            if keys.iter().any(|(known, _)| known == id) {
                return Err("ENCRYPTION_MASTER_KEYS ids must be unique".into());
            }
            keys.push((id.to_owned(), cipher));
        }
        let cipher = crypto::cipher(derived.as_ref()).map_err(written)?;
        keys.push((DERIVED.to_owned(), cipher));
        Ok(Self(keys))
    }

    fn cipher(&self, id: &str) -> Option<&LessSafeKey> {
        self.0.iter().find(|(own, _)| own == id).map(|(_, key)| key)
    }

    pub fn has(&self, master_key_id: &str) -> bool {
        self.cipher(master_key_id).is_some()
    }

    fn open(&self, id: &str, wrapped: &str, context: WrapContext<'_>) -> Result<KeyBytes, Failure> {
        let cipher = self
            .cipher(id)
            .ok_or_else(|| Failure::new(format!("Master key {id} is not configured")))?;
        URL_SAFE
            .decode(wrapped)
            .ok()
            .and_then(|sealed| crypto::open(cipher, &bound_to(context), sealed))
            .map(Zeroizing::new)
            .ok_or_else(|| {
                Failure::new(format!(
                    "Space key could not be unwrapped with master key {id}"
                ))
            })
    }
}

impl KeyProvider for LocalKeyProvider {
    fn active_key_id(&self) -> Result<String, Failure> {
        let first = self.0.first().map(|(id, _)| id.clone());
        first.ok_or_else(|| Failure::new("At least one master key is required"))
    }

    fn wrap<'a>(
        &'a self,
        key: &'a [u8],
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<WrappedKey, Failure>> {
        let wrapped = self.active_key_id().and_then(|master_key_id| {
            let cipher = self
                .cipher(&master_key_id)
                .ok_or_else(|| Failure::new("At least one master key is required"))?;
            let sealed = crypto::seal(cipher, &bound_to(context), key)?;
            Ok(WrappedKey {
                master_key_id,
                wrapped: URL_SAFE.encode(sealed),
            })
        });
        Box::pin(std::future::ready(wrapped))
    }

    fn unwrap<'a>(
        &'a self,
        master_key_id: &'a str,
        wrapped: &'a str,
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<KeyBytes, Failure>> {
        Box::pin(std::future::ready(self.open(
            master_key_id,
            wrapped,
            context,
        )))
    }
}

/// Wraps new keys with an external key manager while keys wrapped by the local master keys keep
/// unwrapping, so `content-encryption rotate` can move them over.
pub struct WithLocalKeys {
    pub external: Arc<dyn KeyProvider>,
    pub local: LocalKeyProvider,
}

impl KeyProvider for WithLocalKeys {
    fn wrap_timeout(&self) -> Option<Duration> {
        self.external.wrap_timeout()
    }

    fn active_key_id(&self) -> Result<String, Failure> {
        self.external.active_key_id()
    }

    fn wrap<'a>(
        &'a self,
        key: &'a [u8],
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<WrappedKey, Failure>> {
        self.external.wrap(key, context)
    }

    fn unwrap<'a>(
        &'a self,
        master_key_id: &'a str,
        wrapped: &'a str,
        context: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<KeyBytes, Failure>> {
        if self.local.has(master_key_id) {
            self.local.unwrap(master_key_id, wrapped, context)
        } else {
            self.external.unwrap(master_key_id, wrapped, context)
        }
    }
}

/// Master keys that could not be read. Only content that needs them fails, with the reason.
pub(crate) struct Unconfigured(pub String);

impl KeyProvider for Unconfigured {
    fn active_key_id(&self) -> Result<String, Failure> {
        Err(Failure::new(self.0.clone()))
    }

    fn wrap<'a>(
        &'a self,
        _: &'a [u8],
        _: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<WrappedKey, Failure>> {
        Box::pin(std::future::ready(Err(Failure::new(self.0.clone()))))
    }

    fn unwrap<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: WrapContext<'a>,
    ) -> BoxFuture<'a, Result<KeyBytes, Failure>> {
        Box::pin(std::future::ready(Err(Failure::new(self.0.clone()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_master_keys_as_node_does() {
        // What `Buffer.from(text, "base64")` gives, in hex.
        let cases = [
            ("aGVsbG8=", "68656c6c6f"),
            ("aGVsbG8", "68656c6c6f"),
            ("aG Vs\nbG8=ignored", "68656c6c6f"),
            ("-_-_", "fbffbf"),
            ("aGVsbG9", "68656c6c6f"),
            ("aGVsb", "68656c"),
            ("", ""),
        ];
        for (text, bytes) in cases {
            assert_eq!(
                hex::encode(lenient_base64(text).as_slice()),
                bytes,
                "{text}"
            );
        }
    }

    #[test]
    fn refuses_master_keys_it_cannot_tell_apart() {
        let with = |keys: &str| {
            let keys = keys.to_owned();
            let env = move |name: &str| match name {
                "ENCRYPTION_KEY" => Some("a".repeat(64)),
                "ENCRYPTION_MASTER_KEYS" => Some(keys.clone()),
                _ => None,
            };
            LocalKeyProvider::from_env(&env).map(|provider| provider.active_key_id().unwrap())
        };
        let key = "ab".repeat(32);
        assert_eq!(with(""), Ok("env".into()));
        assert_eq!(with(&format!(" b:{key}, a:{key}")), Ok("b".into()));
        for wrong in [
            format!("a:{key},a:{key}"),
            format!("env:{key}"),
            format!(":{key}"),
            "a:short".into(),
            key,
        ] {
            assert!(with(&wrong).is_err(), "{wrong}");
        }
    }
}
