//! Which app sent a request. Mirrors `apps/api/src/http/client-build.ts`.

use std::path::Path;
use std::sync::LazyLock;

use http::HeaderMap;
use rakazo_core::headers::joined;
use rakazo_core::js::trim;
use rakazo_core::logging::enrich;
use regress::Regex;

pub const SERVER_BUILD_HEADER: &str = "x-rakazo-build";
const CLIENT_BUILD_HEADER: &str = "x-rakazo-client-build";
const MOBILE_APP_HEADER: &str = "x-rakazo-mobile-app";
const IPAD_HEADER: &str = "x-rakazo-ipad";
const CLIENT_SURFACE_HEADER: &str = "x-rakazo-client-surface";
const CLIENT_SURFACES: [&str; 1] = ["watch"];

/// A build id is the UTC time it was built, to the second, so ids sort by age.
fn is_build_id(value: &str) -> bool {
    value.len() == 14 && value.bytes().all(|digit| digit.is_ascii_digit())
}

/// The web build beside the API. Development servers and images without one have none.
pub fn deployed_web_build(file: &Path) -> Option<String> {
    let build = std::fs::read_to_string(file).ok()?;
    let build = trim(&build);
    is_build_id(build).then(|| build.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Web,
    Mobile,
}

fn kind(name: &str) -> Option<Kind> {
    match name {
        "web" => Some(Kind::Web),
        "mobile" => Some(Kind::Mobile),
        _ => None,
    }
}

fn client_build(header: &str) -> Option<(Kind, &str)> {
    let (name, build) = trim(header).split_once('/')?;
    is_build_id(build).then_some((kind(name)?, build))
}

/// The oldest build of each kind of app the server still answers.
#[derive(Default, Debug)]
pub struct Minimums {
    web: Option<String>,
    mobile: Option<String>,
}

impl Minimums {
    /// Reads `web=20261022093015,mobile=20261001000000`; a typo cannot pass silently.
    pub fn parse(value: &str) -> Result<Self, String> {
        let mut minimums = Self::default();
        for entry in value.split(',').map(trim).filter(|entry| !entry.is_empty()) {
            let parts = entry.split_once('=');
            let parts = parts.map(|(name, build)| (kind(trim(name)), trim(build)));
            let slot = match parts {
                Some((Some(Kind::Web), build)) if is_build_id(build) => {
                    Some((&mut minimums.web, build))
                }
                Some((Some(Kind::Mobile), build)) if is_build_id(build) => {
                    Some((&mut minimums.mobile, build))
                }
                _ => None,
            };
            let Some((slot, build)) = slot else {
                return Err(format!(
                    "Invalid RAKAZO_MIN_CLIENT_BUILD entry \"{entry}\": use web=YYYYMMDDHHMMSS or mobile=YYYYMMDDHHMMSS"
                ));
            };
            *slot = Some(build.to_owned());
        }
        Ok(minimums)
    }

    /// Only an app that names a build older than its kind's minimum is refused.
    pub fn refuse(&self, headers: &HeaderMap) -> bool {
        let Some(header) = joined(headers, CLIENT_BUILD_HEADER) else {
            return false;
        };
        let Some((kind, build)) = client_build(&header) else {
            return false;
        };
        let minimum = match kind {
            Kind::Web => &self.web,
            Kind::Mobile => &self.mobile,
        };
        minimum.as_deref().is_some_and(|minimum| build < minimum)
    }
}

fn browser_os(agent: &str) -> Option<&'static str> {
    let agent = agent.to_ascii_lowercase();
    let has = |part: &str| agent.contains(part);
    let mobile_mac = agent
        .split_once("macintosh")
        .is_some_and(|(_, rest)| rest.contains("mobile/"));
    if has("android") {
        Some("android")
    } else if has("iphone") || has("ipad") || has("ipod") || mobile_mac {
        Some("ios")
    } else if has("windows nt") {
        Some("windows")
    } else if has("macintosh") {
        Some("macos")
    } else if has("cros") {
        Some("chromeos")
    } else if has("linux") {
        Some("linux")
    } else {
        None
    }
}

struct Patterns {
    mobile: Regex,
    desktop: Regex,
    version: Regex,
}

static PATTERNS: LazyLock<Result<Patterns, regress::Error>> = LazyLock::new(|| {
    Ok(Patterns {
        mobile: Regex::new(r"^(ios|android)(?:\/(.{1,40}))?$")?,
        desktop: Regex::with_flags(r"\bRakazo\/(\S{1,40})(?:\s|$)", "i")?,
        version: Regex::new(r"^\d+(\.\d+){0,3}(-(alpha|beta|rc)\.\d+)?(\+[0-9a-f]{8})?$")?,
    })
});

/// Adds the app and its version to what the request logs. Only coarse, checked fields belong
/// there.
pub fn describe(headers: &HeaderMap) {
    let Ok(patterns) = &*PATTERNS else { return };
    let header = |name: &str| joined(headers, name).unwrap_or_default();
    let agent = header("user-agent");
    let app = header(MOBILE_APP_HEADER);
    let mobile = patterns.mobile.find(&app);
    let mobile_part = |group| {
        let range = mobile.as_ref()?.group(group)?;
        app.get(range)
    };
    let electron = agent.contains("Electron/");
    let desktop = if electron {
        let found = patterns.desktop.find(&agent);
        found.and_then(|found| agent.get(found.group(1)?))
    } else {
        None
    };
    let build = header(CLIENT_BUILD_HEADER);
    let build = client_build(&build);
    let os = mobile_part(1).or_else(|| match header(IPAD_HEADER).as_str() {
        "1" => Some("ios"),
        _ => browser_os(&agent),
    });
    let web = build.filter(|(kind, _)| mobile.is_none() && !electron && *kind == Kind::Web);
    let version = mobile_part(2).or(desktop).or(web.map(|(_, build)| build));
    if let Some(os) = os {
        enrich("client.os", os);
    }
    let known = |version: &&str| version.len() <= 40 && patterns.version.find(version).is_some();
    if let Some(version) = version.filter(known) {
        enrich("client.app_version", version);
    }
    if let Some((_, build)) = build {
        enrich("client.build", build);
    }
    let surface = header(CLIENT_SURFACE_HEADER);
    if CLIENT_SURFACES.contains(&surface.as_str()) {
        enrich("client.surface", surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rakazo_core::logging::{current, scope};
    use serde_json::{Map, json};

    async fn described(headers: &[(&'static str, &str)]) -> Map<String, serde_json::Value> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(*name, value.parse().unwrap());
        }
        scope(Default::default(), async {
            describe(&map);
            current().bindings
        })
        .await
    }

    #[tokio::test]
    async fn names_the_app_and_keeps_free_text_out_of_the_log() {
        let phone = described(&[
            (MOBILE_APP_HEADER, "ios/1.12.0"),
            (CLIENT_BUILD_HEADER, "mobile/20261001000000"),
            (CLIENT_SURFACE_HEADER, "watch"),
        ]);
        let expected = json!({
            "client.os": "ios",
            "client.app_version": "1.12.0",
            "client.build": "20261001000000",
            "client.surface": "watch",
        });
        assert_eq!(serde_json::Value::Object(phone.await), expected);
        let desktop = "Mozilla/5.0 (Macintosh) Rakazo/2.0.1 Chrome/1 Electron/40";
        let desktop = described(&[("user-agent", desktop)]).await;
        assert_eq!(desktop["client.app_version"], "2.0.1");
        assert_eq!(desktop["client.os"], "macos");
        let odd = described(&[
            (MOBILE_APP_HEADER, "ios/someone@example.com"),
            (CLIENT_SURFACE_HEADER, "elsewhere"),
        ]);
        assert_eq!(
            serde_json::Value::Object(odd.await),
            json!({"client.os": "ios"})
        );
    }

    #[test]
    fn refuses_only_apps_older_than_their_minimum() {
        let minimums = Minimums::parse(" web = 20261022093015 , ").unwrap();
        let refused = |build: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(CLIENT_BUILD_HEADER, build.parse().unwrap());
            minimums.refuse(&headers)
        };
        assert!(refused("web/20261022093014"));
        for build in [
            "web/20261022093015",
            "mobile/20200101000000",
            "web/1",
            "",
            "web",
        ] {
            assert!(!refused(build), "{build}");
        }
        for typo in [
            "web",
            "web=1",
            "desktop=20261022093015",
            "web=20261022093015=1",
        ] {
            assert!(Minimums::parse(typo).is_err(), "{typo}");
        }
    }
}
