//! Name servers and the bot browser's proxy script, fixed when a computer is created.

use std::net::IpAddr;

use rakazo_core::js::{length, trim};
use serde_json::Value;
use url::Url;

use super::{environment, items};

/// The variable the browser launcher reads for `--proxy-pac-url`.
pub const PAC_ENV: &str = "RAKAZO_BROWSER_PROXY_PAC_URL";
/// Chromium takes the script as one argument; a `data:` URL holds all of it.
const MAX_PAC_URL_LENGTH: usize = 64 * 1024;

fn is_ip(value: &str) -> bool {
    // Node also takes an IPv6 zone.
    let (address, zone) = match value.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (value, None),
    };
    match address.parse() {
        Ok(IpAddr::V4(_)) => zone.is_none(),
        Ok(IpAddr::V6(_)) => {
            zone.is_none_or(|zone| !zone.is_empty() && zone.bytes().all(|b| b.is_ascii_graphic()))
        }
        Err(_) => false,
    }
}

/// `SANDBOX_COMPUTER_DNS`: comma-separated addresses.
pub fn dns(value: Option<&str>) -> Result<Vec<String>, String> {
    let servers = value.unwrap_or_default().split(',').map(trim);
    let servers = servers.filter(|server| !server.is_empty());
    servers
        .map(|server| match is_ip(server) {
            true => Ok(server.to_owned()),
            false => Err(format!("Unsupported SANDBOX_COMPUTER_DNS server: {server}")),
        })
        .collect()
}

pub fn dns_matches(info: &Value, desired: &[String]) -> bool {
    let current = items(info, "/HostConfig/Dns");
    current
        .iter()
        .map(Value::as_str)
        .eq(desired.iter().map(|server| Some(server.as_str())))
}

/// `SANDBOX_COMPUTER_BROWSER_PROXY_PAC_URL`.
pub fn pac_url(value: Option<&str>) -> Result<Option<String>, String> {
    let raw = trim(value.unwrap_or_default());
    if raw.is_empty() {
        return Ok(None);
    }
    let refused = |reason: &str| {
        Err(format!(
            "Unsupported SANDBOX_COMPUTER_BROWSER_PROXY_PAC_URL: {reason}"
        ))
    };
    if length(raw) > MAX_PAC_URL_LENGTH {
        return refused("longer than 64 KiB");
    }
    // The browser launcher passes it as a single flag, so it cannot hold spaces.
    let spaced = |c: char| trim(c.encode_utf8(&mut [0; 4])).is_empty() || c <= ' ' || c == '\u{7f}';
    if raw.chars().any(spaced) {
        return refused("contains whitespace or control characters (base64-encode a data: URL)");
    }
    let Ok(url) = Url::parse(raw) else {
        return refused("expected an absolute http://, https:// or data: URL");
    };
    match url.scheme() {
        "http" | "https" | "data" => Ok(Some(raw.to_owned())),
        other => refused(&format!(
            "expected an http://, https:// or data: URL, received {other}:"
        )),
    }
}

pub fn pac_matches(info: &Value, desired: Option<&str>) -> bool {
    let mut have = environment(info).filter_map(|entry| {
        let (name, value) = entry.split_once('=')?;
        (name == PAC_ENV).then_some(value)
    });
    have.next() == desired && have.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takes_addresses_and_script_urls_only() {
        assert_eq!(dns(Some("1.1.1.1, ::1 ,")).unwrap(), ["1.1.1.1", "::1"]);
        assert!(dns(Some("dns.example")).is_err());
        let info = json!({ "HostConfig": { "Dns": ["1.1.1.1"] } });
        assert!(dns_matches(&info, &["1.1.1.1".into()]) && !dns_matches(&info, &[]));
        assert!(dns_matches(&json!({ "HostConfig": { "Dns": null } }), &[]));

        for url in ["https://p.example/x.pac", "data:,a", "HTTP://p.example/%20"] {
            assert_eq!(pac_url(Some(url)).unwrap().as_deref(), Some(url));
            let info = json!({ "Config": { "Env": [format!("{PAC_ENV}={url}")] } });
            assert!(pac_matches(&info, Some(url)) && !pac_matches(&info, None));
        }
        for url in [
            "p.example",
            "file:///x",
            "data:,a b",
            "data:,a\u{a0}b",
            "data:,\u{1}",
        ] {
            assert!(pac_url(Some(url)).is_err(), "{url}");
        }
    }
}
