//! Lets the desktop app check that the stack it manages is the one answering on loopback.

use hmac::{Hmac, KeyInit, Mac};
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderMap, HeaderValue, Response, StatusCode};
use sha2::Sha256;
use std::net::IpAddr;
use subtle::ConstantTimeEq;

use crate::config::Settings;
use crate::host::{loopback, normalize_host, without_port};
use rakazo_core::body::{Body, full};
use rakazo_core::headers::joined;

pub const PATH: &str = "/.well-known/rakazo-desktop-stack";
const TOKEN_HEADER: &str = "x-rakazo-desktop-stack-token";
const CHALLENGE_HEADER: &str = "x-rakazo-desktop-stack-challenge";
const PROOF_HEADER: &str = "x-rakazo-desktop-stack-proof";
/// Headers a proxy adds. A request carrying one did not come straight from the app.
const PROXY_HEADERS: [&str; 5] = [
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "via",
];

/// The host a challenge was sent to, or none when the stack cannot vouch for it: a proxy
/// forwarded the request, or it names a loopback address other than the one it reached.
fn challenged_host(headers: &HeaderMap, reached: IpAddr) -> Option<String> {
    if PROXY_HEADERS.iter().any(|name| headers.contains_key(*name)) {
        return None;
    }
    let host = normalize_host(headers.get("host")?.to_str().ok()?)?;
    if let (Ok(named), Some(reached)) = (without_port(&host).parse(), loopback(reached))
        && loopback(named) != Some(reached)
    {
        return None;
    }
    Some(host)
}

fn proof(settings: &Settings, headers: &HeaderMap, reached: IpAddr) -> Option<String> {
    let token = settings.stack_token.reveal();
    let challenge = joined(headers, CHALLENGE_HEADER)?;
    let well_formed = (32..=128).contains(&challenge.len())
        && challenge
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if token.is_empty() || settings.image_tag.is_empty() || !well_formed {
        return None;
    }
    let host = challenged_host(headers, reached)?;
    // A list leaves no doubt where one field ends and the next begins.
    let subject = serde_json::to_string(&[
        "rakazo-desktop-stack-identity-v2",
        &challenge,
        &settings.image_tag,
        &host,
    ])
    .ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).ok()?;
    mac.update(subject.as_bytes());
    Some(hex::encode(mac.finalize().into_bytes()))
}

fn holds_token(settings: &Settings, headers: &HeaderMap) -> bool {
    let expected = settings.stack_token.reveal();
    !expected.is_empty()
        && joined(headers, TOKEN_HEADER)
            .is_some_and(|supplied| bool::from(supplied.as_bytes().ct_eq(expected.as_bytes())))
}

pub fn respond(settings: &Settings, headers: &HeaderMap, reached: IpAddr) -> Response<Body> {
    let proof = proof(settings, headers, reached);
    if proof.is_none() && !holds_token(settings, headers) {
        let mut refused = Response::new(full("Not found"));
        *refused.status_mut() = StatusCode::NOT_FOUND;
        return refused;
    }
    let body = serde_json::json!({ "ok": true, "imageTag": settings.image_tag }).to_string();
    let mut response = Response::new(full(body));
    let headers = response.headers_mut();
    if let Some(proof) = proof.and_then(|proof| HeaderValue::from_str(&proof).ok()) {
        headers.insert(PROOF_HEADER, proof);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}
