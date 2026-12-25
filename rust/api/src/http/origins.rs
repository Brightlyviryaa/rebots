//! Which pages may call the API. Mirrors `apps/api/src/auth/trusted-origins.ts` and the origin
//! list of `packages/auth/src/index.ts`.

use std::collections::HashSet;

use http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_EXPOSE_HEADERS,
    AUTHORIZATION, COOKIE, ORIGIN, VARY,
};
use http::{HeaderMap, HeaderValue};
use rakazo_core::headers::joined;
use rakazo_core::js::trim;
use url::Url;

/// Native apps always send this scheme.
const APP_SCHEME: &str = "rakazo://";
/// The mobile app's web development server, trusted only outside production.
const EXPO_ORIGINS: [&str; 4] = [
    "http://localhost:8081",
    "http://127.0.0.1:8081",
    "http://localhost:19006",
    "http://127.0.0.1:19006",
];

fn with_host(origin: &Url, host: &str) -> Option<String> {
    let mut twin = origin.clone();
    twin.set_host(Some(host)).ok()?;
    Some(twin.origin().ascii_serialization())
}

/// Other spellings of an origin that are the same place.
fn variants(origin: &str) -> Vec<String> {
    let Ok(url) = Url::parse(origin) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let host = url.host_str().unwrap_or_default();
    if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        let twins = ["localhost", "127.0.0.1"].into_iter();
        found.extend(twins.filter_map(|twin| with_host(&url, twin)));
    }
    if matches!(url.scheme(), "http" | "https") {
        found.push(url.origin().ascii_serialization());
    }
    if matches!(host, "localhost" | "127.0.0.1") {
        found.extend(with_host(&url, "[::1]"));
    }
    found
}

/// Whether a browser's cookies say who sent the request.
fn by_cookies(headers: &HeaderMap) -> bool {
    let bearer = joined(headers, AUTHORIZATION).is_some_and(|value| value.starts_with("Bearer "));
    headers.contains_key(COOKIE) && !bearer
}

pub struct Origins {
    web: HeaderValue,
    trusted: HashSet<String>,
}

impl Origins {
    /// `own` are the addresses of this install, the web app's first; `extra` are trusted exactly
    /// as they are written.
    pub fn new(
        web: &str,
        own: &[&str],
        extra: Vec<String>,
        production: bool,
    ) -> Result<Self, String> {
        let mut trusted: HashSet<String> = extra.into_iter().collect();
        let expo: &[&str] = if production { &[] } else { &EXPO_ORIGINS };
        let listed = [web].into_iter().chain(own.iter().copied());
        for origin in listed.chain(expo.iter().copied()) {
            if !origin.is_empty() && origin != APP_SCHEME {
                trusted.extend(variants(origin));
                trusted.insert(origin.to_owned());
            }
        }
        Ok(Self {
            web: HeaderValue::from_str(web).map_err(|_| "WEB_ORIGIN is not an origin")?,
            trusted,
        })
    }

    fn trusts(&self, origin: &str) -> bool {
        origin.is_empty() || origin.starts_with(APP_SCHEME) || self.trusted.contains(origin)
    }

    /// Whether a browser's cookies came with a request another site started. `SameSite=Lax` still
    /// sends them from a sibling subdomain.
    pub fn cross_site_cookies(&self, headers: &HeaderMap) -> bool {
        by_cookies(headers) && joined(headers, ORIGIN).is_some_and(|origin| !self.trusts(&origin))
    }

    /// The same, and also a page another site opened or embedded. Browsers name no origin then,
    /// only what kind of site it was.
    pub fn cross_site_get(&self, headers: &HeaderMap) -> bool {
        let site = joined(headers, "sec-fetch-site").unwrap_or_default();
        let site = trim(&site).to_lowercase();
        self.cross_site_cookies(headers)
            || by_cookies(headers)
                && !headers.contains_key(ORIGIN)
                && matches!(site.as_str(), "cross-site" | "same-site")
    }

    /// Lets the page that sent the request read the answer, when it is one of ours.
    pub fn allow(&self, request: &HeaderMap, answer: &mut HeaderMap) {
        let origin = joined(request, ORIGIN).unwrap_or_default();
        let allowed = if origin.is_empty() {
            Some(self.web.clone())
        } else if self.trusts(&origin) {
            HeaderValue::from_str(&origin).ok()
        } else {
            None
        };
        if let Some(allowed) = allowed {
            answer.insert(ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
        }
        answer.insert(
            ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        answer.insert(
            ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("x-rakazo-build,x-voice-id"),
        );
        answer.append(VARY, HeaderValue::from_static("Origin"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusts_this_install_and_its_loopback_twins_only() {
        let extra = vec!["https://box.example".to_owned()];
        let web = "http://localhost:5173";
        let origins = Origins::new(web, &["https://api.example:8443/base"], extra, true).unwrap();
        for origin in [
            "",
            "rakazo://",
            "http://localhost:5173",
            "http://127.0.0.1:5173",
            "http://[::1]:5173",
            "https://api.example:8443",
            "https://box.example",
        ] {
            assert!(origins.trusts(origin), "{origin}");
        }
        for origin in [
            "null",
            "http://localhost:8081",
            "http://localhost",
            "https://api.example",
            "https://evil.example",
            "https://box.example.evil.example",
        ] {
            assert!(!origins.trusts(origin), "{origin}");
        }
        assert!(
            Origins::new(web, &[], vec![], false)
                .unwrap()
                .trusts("http://localhost:8081")
        );
    }
}
