//! Asks a provider which logins it has. Both sides sign what they send with keys made from the one
//! they share, and an answer that is not exactly right counts as none. Mirrors
//! `external-credentials.ts`; `docs/external-credentials.md` describes the protocol.

use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::hmac;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{HeaderMap, HeaderValue};
use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{Answered, fetch};
use rakazo_core::{body, js, random, sealed};
use rakazo_db::content::crypto::{cipher, derive, open};
use rakazo_db::value::Timestamp;
use tokio::time::Instant;

use crate::models::outside::request;
use crate::rpc::Services;

const PATH: &str = "/v1/catalog";
const LIMIT: Duration = Duration::from_secs(10);
const LONGEST: usize = 64 * 1024;
const SIGNATURE: &str = "x-ecp-sig";

/// A provider, and what it and this server know of each other.
pub struct Pairing<'a> {
    pub connection: &'a str,
    pub user: &'a str,
    pub origin: &'a str,
    pub key: &'a sealed::Key,
}

/// Why an answer could not be used. It never quotes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Refused,
    Unavailable,
    Invalid,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::Unavailable => "unavailable",
            Self::Invalid => "invalid",
        }
    }
}

impl Pairing<'_> {
    /// Signs with one of the keys that are made from the shared one.
    fn sign(&self, purpose: &str, parts: &[&str]) -> Result<String, Failure> {
        let key = derive(self.key.as_ref(), b"", purpose.as_bytes())?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_ref());
        Ok(hex::encode(hmac::sign(&key, parts.join("\n").as_bytes())))
    }

    async fn ask(&self, services: &Services, nonce: &str) -> Result<Answered, Failure> {
        let at = Timestamp::now().0.to_string();
        let signed = ["req", "GET", PATH, &at, nonce, &sealed::digest("")];
        let signature = self.sign("ecp1 req", &signed)?;
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-ecp-connection", self.connection),
            ("x-ecp-ts", &at),
            ("x-ecp-nonce", nonce),
            (SIGNATURE, &signature),
        ] {
            let value = HeaderValue::from_str(value).map_err(|error| Failure::of(&error))?;
            headers.insert(name, value);
        }
        let request = request(&format!("{}{PATH}", self.origin), headers, body::empty())?;
        let answer = fetch(&services.outside.plain, request, LIMIT, LONGEST).await?;
        // A redirect could send the signed request elsewhere.
        if matches!(answer.status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Err(Failure::new("fetch failed"));
        }
        Ok(answer)
    }

    /// What an answer holds, when it is this provider's to this very request.
    fn read(&self, headers: &HeaderMap, body: &[u8], salt: &[u8], nonce: &str) -> Option<String> {
        let expected = ["res", nonce, "200", &sealed::digest(body)];
        let expected = self.sign("ecp1 res", &expected).ok()?;
        let mut signatures = headers.get_all(SIGNATURE).iter();
        let (Some(given), None) = (signatures.next(), signatures.next()) else {
            return None;
        };
        verify_slices_are_equal(given.as_bytes(), expected.as_bytes()).ok()?;
        let answer: Value = js::parse_json(&String::from_utf8_lossy(body)).ok()?;
        let echoes = [
            ("connectionId", self.connection),
            ("userId", self.user),
            ("nonce", nonce),
            ("status", "ok"),
        ];
        let echoes = echoes
            .iter()
            .all(|(name, value)| answer.at(name).as_str() == Some(value));
        if answer.at("v").as_number() != Some(1.0) || !echoes {
            return None;
        }
        self.open(answer.at("payload").as_str()?, salt, nonce)
    }

    fn open(&self, payload: &str, salt: &[u8], nonce: &str) -> Option<String> {
        let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
        let key = derive(self.key.as_ref(), salt, b"ecp1 enc").ok()?;
        // A list is of no item and no site.
        let bound = ["catalog", self.connection, "", "", nonce].join("\n");
        let opened = open(&cipher(key.as_ref()).ok()?, bound.as_bytes(), payload)?;
        Some(String::from_utf8_lossy(&opened).into_owned())
    }

    /// The provider's list of logins as it sent it, which holds none of their values.
    pub async fn list(&self, services: &Services) -> Result<String, Reason> {
        let began = Instant::now();
        let salt = random::bytes::<16>().map_err(|_| Reason::Unavailable)?;
        let nonce = URL_SAFE_NO_PAD.encode(salt);
        let (outcome, listed) = match self.ask(services, &nonce).await {
            Err(_) => ("network", Err(Reason::Unavailable)),
            Ok(answer) => {
                let status = answer.status.as_u16();
                let outcome = match status {
                    200 => "ok",
                    401 => "unauthorized",
                    403 => "not_available",
                    429 => "rate_limited",
                    500.. => "unavailable",
                    _ => "other",
                };
                match answer.body {
                    Ok(body) if status == 200 => {
                        let read = self.read(&answer.headers, &body, &salt, &nonce);
                        let outcome = if read.is_some() { outcome } else { "invalid" };
                        (outcome, read.ok_or(Reason::Invalid))
                    }
                    Err(_) if status == 200 => ("invalid", Err(Reason::Invalid)),
                    Err(_) => (outcome, Err(Reason::Invalid)),
                    Ok(_) if status == 403 => (outcome, Err(Reason::Refused)),
                    Ok(_) => (outcome, Err(Reason::Unavailable)),
                }
            }
        };
        let took = began.elapsed().as_secs_f64() * 1_000.0;
        let fields = [
            ("connectionId", self.connection.into()),
            ("path", PATH.into()),
            ("outcome", outcome.into()),
            ("ms", (took.round() as u64).into()),
        ];
        services.log.info("credential_provider.request", &fields);
        listed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of the protocol, which gateways are tested with too.
    #[test]
    fn signs_and_opens_as_the_protocol_says() {
        let told: Value = js::parse_json(include_str!(
            "../../../../../packages/adapters/src/credential-providers/ecp1-vectors.json"
        ))
        .unwrap();
        let text = |value: &Value, name| value.at(name).as_str().unwrap().to_owned();
        let key: [u8; 32] = hex::decode(text(&told, "masterKeyHex"))
            .unwrap()
            .try_into()
            .unwrap();
        let pairing = Pairing {
            connection: &text(&told, "connectionId"),
            user: &text(&told, "userId"),
            origin: "",
            key: &key.into(),
        };
        let one = |list, name, value: &str| {
            let mut list = told.at(list).as_array().unwrap().iter();
            list.find(|one| one.at(name).as_str() == Some(value))
                .unwrap()
                .clone()
        };
        let request = one("requests", "path", PATH);
        let signed = pairing.sign("ecp1 req", &[&text(&request, "canonical")]);
        assert_eq!(signed.unwrap(), text(&request, "sig"));
        let list = one("encryption", "kind", "catalog");
        let nonce = text(&list, "nonce");
        let salt = URL_SAFE_NO_PAD.decode(&nonce).unwrap();
        let payload = text(&list, "payload");
        let opened = pairing.open(&payload, &salt, &nonce);
        assert_eq!(opened, Some(text(&list, "plaintext")));
        assert_eq!(pairing.open(&payload, &salt, "another"), None);
        assert_eq!(pairing.open(&format!("{payload}="), &salt, &nonce), None);
    }
}
