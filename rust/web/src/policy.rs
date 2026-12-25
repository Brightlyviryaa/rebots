//! Content-Security-Policy for the documents this server sends. Mirrors
//! `packages/contracts/src/clients/content-security-policy.ts`; the test reads the TypeScript
//! output from `generated/policies.json`.

use regex::Regex;

pub const REPORTING_ENDPOINTS: &str = "csp=\"/api/csp-report\"";
pub const SCREEN_RUNTIME_PATH: &str = "/computer-screen/sdk/ASP/container.html";
const SCREEN_PREFIX: &str = "/computer-screen/";
const VIEWER_POLICY: &str = "frame-ancestors 'self'";
const VIEWER_PATHS: [&str; 2] = ["/html-viewer.html", "/mcp-app-viewer.html"];
/// Proxied responses keep their own headers; the screen proxy sets its own sandbox policy.
const PASSTHROUGH: [&str; 3] = ["/api", "/rpc", "/novnc"];
const CRISP: &str = "https://client.crisp.chat";

#[derive(Default)]
pub struct Extensions {
    pub script_src: Vec<String>,
    pub connect_src: Vec<String>,
    pub crisp: bool,
}

pub fn app_policy(extensions: &Extensions) -> String {
    let own = |rest: &[String]| {
        std::iter::once("'self'".to_owned())
            .chain(rest.iter().cloned())
            .collect::<Vec<_>>()
    };
    let fixed = |sources: &str| sources.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let mut directives: Vec<(&str, Vec<String>)> = vec![
        ("default-src", fixed("'self'")),
        ("script-src", own(&extensions.script_src)),
        ("style-src", fixed("'self' 'unsafe-inline'")),
        ("img-src", fixed("'self' data: blob: https:")),
        ("font-src", fixed("'self' data:")),
        ("media-src", fixed("'self' blob:")),
        ("connect-src", own(&extensions.connect_src)),
        ("frame-src", fixed("'self' blob:")),
        ("object-src", fixed("'none'")),
        ("base-uri", fixed("'self'")),
        ("form-action", fixed("'self'")),
        ("frame-ancestors", fixed("'none'")),
        ("report-uri", fixed("/api/csp-report")),
        ("report-to", fixed("csp")),
    ];
    if extensions.crisp {
        for (name, sources) in [
            ("script-src", vec![CRISP]),
            (
                "connect-src",
                vec![
                    CRISP,
                    "https://storage.crisp.chat",
                    "wss://client.relay.crisp.chat",
                ],
            ),
            ("style-src", vec![CRISP]),
            ("font-src", vec![CRISP]),
            ("media-src", vec![CRISP]),
            ("worker-src", vec!["'self'", "blob:", CRISP]),
        ] {
            if !directives.iter().any(|(existing, _)| *existing == name) {
                directives.push((name, Vec::new()));
            }
            for (_, existing) in directives
                .iter_mut()
                .filter(|(existing, _)| *existing == name)
            {
                for source in &sources {
                    if !existing.iter().any(|known| known == source) {
                        existing.push((*source).to_owned());
                    }
                }
            }
        }
    }
    directives
        .iter()
        .map(|(name, sources)| format!("{name} {}", sources.join(" ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Which policy a served path gets, or none when the response keeps its own.
#[derive(Debug, PartialEq, Eq)]
pub enum PolicyKind {
    App,
    Viewer,
    Screen,
    Runtime,
}

pub fn policy_for(pathname: &str) -> Option<PolicyKind> {
    let proxied = PASSTHROUGH.iter().any(|prefix| {
        pathname
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    if proxied {
        None
    } else if VIEWER_PATHS.contains(&pathname) {
        Some(PolicyKind::Viewer)
    } else if pathname == SCREEN_RUNTIME_PATH {
        Some(PolicyKind::Runtime)
    } else if pathname.starts_with(SCREEN_PREFIX) {
        Some(PolicyKind::Screen)
    } else {
        Some(PolicyKind::App)
    }
}

/// The policies that do not depend on settings.
pub struct FixedPolicies {
    pub viewer: String,
    pub screen: String,
    pub runtime: String,
}

pub fn fixed_policies() -> Result<FixedPolicies, String> {
    let generated: serde_json::Value =
        serde_json::from_str(include_str!("../generated/policies.json"))
            .map_err(|error| error.to_string())?;
    let read = |name: &str| {
        generated
            .get(name)
            .and_then(|policy| policy.as_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("generated/policies.json has no {name}"))
    };
    Ok(FixedPolicies {
        viewer: VIEWER_POLICY.into(),
        screen: read("screen")?,
        runtime: read("runtime")?,
    })
}

/// An operator's extra origins. Anything but an https origin is refused, so a typo cannot widen
/// the policy to a keyword, a scheme or every host.
pub fn parse_sources(setting: &str, value: Option<&str>) -> Result<Vec<String>, String> {
    let label = "[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?";
    let source = Regex::new(&format!(
        r"(?i-u)^https://(?:\*\.{label}(?:\.{label})+|{label}(?:\.{label})*)(?::([0-9]{{1,5}}))?$"
    ))
    .map_err(|error| error.to_string())?;
    let mut sources = Vec::new();
    let mut invalid = Vec::new();
    for entry in value
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|entry| !entry.is_empty())
    {
        let valid = source.captures(entry).is_some_and(|found| {
            found
                .get(1)
                .is_none_or(|port| port.as_str().parse::<u16>().is_ok_and(|port| port != 0))
        });
        let lower = entry.to_lowercase();
        if !valid {
            invalid.push(entry);
        } else if !sources.contains(&lower) {
            sources.push(lower);
        }
    }
    if invalid.is_empty() {
        Ok(sources)
    } else {
        Err(format!(
            "{setting} accepts only https:// origins such as https://cdn.example.com or https://*.example.com. Invalid: {}",
            invalid.join(" ")
        ))
    }
}

/// Whether the Crisp chat widget is on; a malformed id refuses to start.
pub fn crisp_enabled(value: Option<&str>) -> Result<bool, String> {
    let id = value.unwrap_or_default().trim();
    if id.is_empty() {
        return Ok(false);
    }
    let groups: Vec<&str> = id.split('-').collect();
    let valid = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if valid {
        Ok(true)
    } else {
        Err("CRISP_WEBSITE_ID must be a Crisp website ID".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_policies_the_typescript_server_sends() {
        let generated: serde_json::Value =
            serde_json::from_str(include_str!("../generated/policies.json")).unwrap();
        let expected = |name: &str| generated[name].as_str().unwrap().to_owned();
        assert_eq!(app_policy(&Extensions::default()), expected("app"));
        let extended = Extensions {
            script_src: parse_sources(
                "S",
                Some("https://CDN.example.com, https://*.example.com:8443"),
            )
            .unwrap(),
            connect_src: parse_sources("S", Some("https://a.example https://a.example")).unwrap(),
            crisp: true,
        };
        assert_eq!(app_policy(&extended), expected("extended"));
        assert_eq!(fixed_policies().unwrap().viewer, expected("viewer"));
        assert_eq!(REPORTING_ENDPOINTS, expected("reporting"));
    }

    #[test]
    fn refuses_sources_that_would_widen_the_policy() {
        for bad in [
            "*",
            "https:",
            "'unsafe-inline'",
            "http://a.example",
            "https://*.com",
            "https://a.example/path",
            "https://a.example:0",
            "https://a.example:65536",
            "https://a;b",
        ] {
            assert!(parse_sources("S", Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn leaves_only_proxied_paths_without_a_policy() {
        assert_eq!(policy_for("/api/x"), None);
        assert_eq!(policy_for("/rpc"), None);
        assert_eq!(policy_for("/apiary"), Some(PolicyKind::App));
        assert_eq!(
            policy_for("/computer-screen/screen.html"),
            Some(PolicyKind::Screen)
        );
        assert_eq!(policy_for(SCREEN_RUNTIME_PATH), Some(PolicyKind::Runtime));
        assert_eq!(policy_for("/html-viewer.html"), Some(PolicyKind::Viewer));
    }
}
