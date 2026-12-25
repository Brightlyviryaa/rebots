//! What a `Host` header or an address names, as `api-proxy.ts` and `desktop-stack-identity.ts`
//! read it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn is_ipv6(host: &str) -> bool {
    host.split_once('%')
        .map_or(host, |(address, _)| address)
        .parse::<Ipv6Addr>()
        .is_ok()
}

/// Whether this server answers for the `Host` it was asked as. Addresses and this machine's own
/// names always pass: DNS rebinding, which this check stops, needs a name.
pub fn host_allowed(host: Option<&str>, allowed_hosts: &[String]) -> bool {
    let Some(host) = host else { return true };
    let lower = host.to_ascii_lowercase();
    if lower.starts_with("file:") || lower.find("-extension:").is_some_and(|at| at > 0) {
        return true;
    }
    let trimmed = host.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        return rest
            .split_once(']')
            .is_some_and(|(address, _)| is_ipv6(address));
    }
    let hostname = trimmed.split(':').next().unwrap_or_default();
    if hostname.parse::<Ipv4Addr>().is_ok()
        || hostname == "localhost"
        || hostname.ends_with(".localhost")
    {
        return true;
    }
    allowed_hosts.iter().any(|allowed| {
        allowed == hostname
            || allowed
                .strip_prefix('.')
                .is_some_and(|base| base == hostname || hostname.ends_with(allowed.as_str()))
    })
}

/// A `Host` the way a URL writes it, or none when it is not a bare host with an optional port.
pub fn normalize_host(host: &str) -> Option<String> {
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "@/?#".contains(c)) {
        return None;
    }
    let url = url::Url::parse(&format!("http://{host}")).ok()?;
    let bare = url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    let name = url.host_str().filter(|_| bare)?;
    Some(match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    })
}

/// The name in a normalized host, without its port and brackets.
pub fn without_port(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    }
}

/// An IPv4-mapped IPv6 address is the IPv4 address it carries.
pub fn loopback(address: IpAddr) -> Option<IpAddr> {
    Some(address.to_canonical()).filter(IpAddr::is_loopback)
}

/// `localhost` or a loopback address, with or without brackets.
pub fn is_localhost_or_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<IpAddr>()
            .is_ok_and(|address| loopback(address).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admits_configured_names_and_addresses_only() {
        let allowed = ["app.example.test".to_owned(), ".wild.test".to_owned()];
        for host in [
            None,
            Some("app.example.test"),
            Some("app.example.test:5173"),
            Some("wild.test"),
            Some("a.wild.test:1"),
            Some("localhost:5173"),
            Some("x.localhost"),
            Some("10.0.0.5:1"),
            Some("[::1]:5173"),
            Some("chrome-extension://abc"),
            Some("file://"),
        ] {
            assert!(host_allowed(host, &allowed), "{host:?}");
        }
        for host in [
            "evil.example",
            "app.example.test.evil.example",
            "notwild.test",
            "localhost.evil.example",
            "[evil]",
            "[::1",
            "",
            "127.0.0.1.evil.example",
            "-extension:x",
        ] {
            assert!(!host_allowed(Some(host), &allowed), "{host}");
        }
    }

    #[test]
    fn writes_hosts_as_a_url_does() {
        assert_eq!(normalize_host("LocalHost:80").as_deref(), Some("localhost"));
        assert_eq!(
            normalize_host("[0:0::1]:5173").as_deref(),
            Some("[::1]:5173")
        );
        for bad in [
            "",
            "a b",
            "user@host",
            "host/path",
            "host?x",
            "host\\x",
            "host:99999",
        ] {
            assert_eq!(normalize_host(bad), None, "{bad}");
        }
    }
}
