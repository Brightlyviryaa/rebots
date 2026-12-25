//! Signed cookies as Better Auth reads them.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use percent_encoding::percent_decode_str;
use rakazo_core::js::trim;
use rakazo_core::secrets::Secret;
use sha2::Sha256;

/// Every cookie of a `Cookie` header, in order and still encoded.
fn pairs(header: &str) -> impl Iterator<Item = (&str, &str)> {
    header.split(';').filter_map(|part| {
        let (name, value) = part.split_once('=')?;
        let value = trim(value);
        let value = match value.strip_prefix('"') {
            Some(quoted) => {
                let mut inner = quoted.chars();
                inner.next_back();
                inner.as_str()
            }
            None => value,
        };
        Some((trim(name), value))
    })
}

/// Whether a `Cookie` header has a cookie whose name starts with this.
pub fn any_named(header: &str, prefix: &str) -> bool {
    pairs(header).any(|(name, _)| name.starts_with(prefix))
}

/// `decodeURIComponent`, or the text itself where that throws.
pub fn decoded(text: &str) -> String {
    let valid = text.split('%').skip(1).all(|rest| {
        let digits = rest.get(..2);
        digits.is_some_and(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
    });
    let decoded = percent_decode_str(text).decode_utf8();
    match decoded {
        Ok(decoded) if valid => decoded.into_owned(),
        _ => text.to_owned(),
    }
}

/// The first cookie of this name.
pub fn cookie(header: &str, name: &str) -> Option<String> {
    let (_, value) = pairs(header).find(|(own, _)| *own == name)?;
    Some(decoded(value))
}

/// What a value signed with `secret` says, when the signature is its own.
pub fn signed<'a>(value: &'a str, secret: &Secret) -> Option<&'a str> {
    let (said, signature) = value.rsplit_once('.')?;
    let signature = STANDARD.decode(signature).ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.reveal().as_bytes()).ok()?;
    mac.update(said.as_bytes());
    mac.verify_slice(&signature).ok()?;
    (!said.is_empty()).then_some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_first_cookie_of_a_name() {
        let header = r#"a=1; b="two";c = x%2By%3D ;b=3; flag; d=%zz; e=a=b"#;
        for (name, value) in [
            ("a", "1"),
            ("b", "two"),
            ("c", "x+y="),
            ("d", "%zz"),
            ("e", "a=b"),
        ] {
            assert_eq!(cookie(header, name).as_deref(), Some(value), "{name}");
        }
        assert_eq!(cookie(header, "flag"), None);
        assert!(any_named(header, "a"));
        assert!(!any_named(header, "fl"));
    }

    #[test]
    fn believes_only_its_own_signature() {
        let secret = Secret::new("fixture-secret");
        let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-secret").unwrap();
        mac.update(b"token123");
        let own = format!("token123.{}", STANDARD.encode(mac.finalize().into_bytes()));
        assert_eq!(signed(&own, &secret), Some("token123"));
        assert_eq!(signed(&own, &Secret::new("other")), None);
        let other = own.replace("token123", "token124");
        for bad in [other.as_str(), "token123", "token123.", ""] {
            assert_eq!(signed(bad, &secret), None, "{bad}");
        }
    }
}
