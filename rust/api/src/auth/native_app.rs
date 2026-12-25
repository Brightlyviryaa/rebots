//! Which of our own apps a request comes from. Mirrors `nativeDeviceRequest` in
//! `apps/api/src/http/rpc-route.ts`.

use http::HeaderMap;
use http::header::{AUTHORIZATION, COOKIE, HeaderValue, ORIGIN};

/// What the desktop app's page adds, which other pages cannot.
const NATIVE_DEVICE: &str = "sec-rakazo-native-device";

/// An app that can answer for the machine it runs on: the mobile app with its token, or the
/// desktop app's page with its cookie. The key each such request carries, not this, is what ties
/// one to a running app.
#[derive(Clone, Copy, PartialEq)]
pub enum NativeApp {
    Mobile,
    Desktop,
}

impl NativeApp {
    pub fn of(headers: &HeaderMap) -> Option<Self> {
        let authorization = headers.get(AUTHORIZATION).map(HeaderValue::as_bytes);
        if authorization.is_some_and(|sent| sent.starts_with(b"Bearer ")) {
            let is_app = headers
                .get(ORIGIN)
                .is_some_and(|origin| origin == "rakazo://");
            return is_app.then_some(Self::Mobile);
        }
        let is_marked = headers.get(NATIVE_DEVICE).is_some_and(|mark| mark == "1");
        let is_page = is_marked && headers.contains_key(COOKIE);
        is_page.then_some(Self::Desktop)
    }
}
