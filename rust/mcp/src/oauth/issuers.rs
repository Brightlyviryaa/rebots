//! What is known of a few authorization servers. Mirrors
//! `packages/core/src/integrations/mcp-oauth-issuers.ts`.

use rakazo_core::js;
use url::Url;

pub const GOOGLE: &str = "https://accounts.google.com/";
const META_ADS: &str = "https://www.facebook.com/ads";

#[derive(Clone, Copy, Default)]
pub struct Known {
    /// It says that it registers clients, but only registers approved ones.
    pub restricted: bool,
    /// Further parameters of a sign-in where none were entered.
    pub params: Option<&'static str>,
    /// Whether it lets people pick another account when it is asked to.
    pub picks_account: bool,
}

pub fn known(server: Option<&str>) -> Known {
    let url = server.and_then(|server| Url::parse(js::trim(server)).ok());
    let is = |known: &str| {
        url.as_ref().is_some_and(|url| {
            url.as_str() == known
                || url.origin().ascii_serialization() == known.trim_end_matches('/')
        })
    };
    if is(META_ADS) {
        return Known {
            restricted: true,
            ..Known::default()
        };
    }
    if is(GOOGLE) {
        return Known {
            params: Some("access_type=offline&prompt=consent"),
            picks_account: true,
            ..Known::default()
        };
    }
    Known::default()
}
