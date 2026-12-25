//! Who a web address belongs to. Mirrors `packages/core/src/primitives/egress.ts`.

use std::collections::HashMap;
use std::sync::LazyLock;

use url::{Host, Url};

use crate::js::trim;

/// The public suffix list, written by `packages/core/src/primitives/rust-suffixes.test.ts`.
const LIST: &str = include_str!("../generated/suffixes.txt");

#[derive(Default)]
struct Suffixes {
    /// Every suffix, and every name on the way to one, by whether it is a suffix itself.
    rules: HashMap<&'static str, bool>,
    /// Names a wildcard would make a suffix, which are sites after all.
    exceptions: HashMap<&'static str, bool>,
}

static SUFFIXES: LazyLock<Suffixes> = LazyLock::new(|| {
    let mut read = Suffixes::default();
    let names = LIST.lines().filter_map(|line| line.split(' ').next());
    for name in names {
        let (names, name) = match name.strip_prefix('!') {
            Some(name) => (&mut read.exceptions, name),
            None => (&mut read.rules, name),
        };
        names.insert(name, true);
        let mut rest = name;
        while let Some((_, parent)) = rest.split_once('.') {
            names.entry(parent).or_insert(false);
            rest = parent;
        }
    }
    read
});

/// Where in `host` the longest name starts that is in `names`, one label at a time from the end.
/// A label's own rule goes before a wildcard's.
fn longest(host: &str, names: &HashMap<&'static str, bool>) -> Option<usize> {
    let mut found = None;
    let mut under = String::new();
    let mut end = host.len();
    loop {
        let start = host.get(..end)?.rfind('.').map_or(0, |dot| dot + 1);
        let label = host.get(start..end)?;
        let child = |label: &str| match under.as_str() {
            "" => label.to_owned(),
            under => format!("{label}.{under}"),
        };
        let own = child(label);
        let name = if names.contains_key(own.as_str()) {
            own
        } else {
            child("*")
        };
        match names.get(name.as_str()) {
            Some(suffix) if !label.is_empty() => {
                if *suffix {
                    found = Some(start);
                }
            }
            _ => return found,
        }
        if start == 0 {
            return found;
        }
        under = name;
        end = start - 1;
    }
}

/// Whether anyone can register names under this one, such as `com` or `co.uk`.
pub fn is_public_suffix(host: &str) -> bool {
    !host.is_empty() && registered(host).is_none()
}

/// The name someone registered: a public suffix and the label before it. Shared hosts count each
/// tenant as a site of its own, so trusting one never trusts another.
fn registered(host: &str) -> Option<&str> {
    let suffix = match longest(host, &SUFFIXES.exceptions) {
        // What an exception names is registered itself.
        Some(start) => host.get(start..)?.find('.').map(|dot| start + dot + 1)?,
        None => longest(host, &SUFFIXES.rules)
            .unwrap_or_else(|| host.rfind('.').map_or(0, |dot| dot + 1)),
    };
    let named = host.trim_start_matches('.');
    if host.len() - suffix == named.len() {
        return None;
    }
    let before = host.get(..suffix.checked_sub(1)?)?;
    host.get(before.rfind('.').map_or(0, |dot| dot + 1)..)
}

/// The site a web address is sent to, which every subdomain belongs to: the registered name, or
/// the address itself for an IP address. Nothing for what is no web address.
pub fn url_site(address: &str) -> Option<String> {
    let url = Url::parse(trim(address)).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = match url.host()? {
        Host::Domain(host) => host.to_lowercase(),
        address => return Some(address.to_string()),
    };
    let host = host.strip_suffix('.').unwrap_or(&host);
    // Any further dots at the end name nothing.
    let bare = match host.trim_end_matches('.') {
        "" => host.get(..1)?,
        bare => bare,
    };
    // Without those dots it can be an IP address after all.
    let address = Url::parse(&format!("http://{bare}"))
        .is_ok_and(|url| matches!(url.host(), Some(Host::Ipv4(_))));
    let site = registered(bare).filter(|_| !address);
    Some(site.unwrap_or(host).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_who_registered_an_address() {
        for (address, site) in [
            (" https://docs.Example.com/a?b ", Some("example.com")),
            ("http://a.b.co.uk", Some("b.co.uk")),
            ("https://co.uk", Some("co.uk")),
            ("https://alice.github.io", Some("alice.github.io")),
            ("https://www.a.city.kobe.jp", Some("city.kobe.jp")),
            ("https://a.b.c.kobe.jp", Some("b.c.kobe.jp")),
            ("https://a.unlisted", Some("a.unlisted")),
            ("https://localhost:3000", Some("localhost")),
            ("https://example.com..", Some("example.com")),
            ("http://127.1", Some("127.0.0.1")),
            ("http://127.0.0.1..", Some("127.0.0.1.")),
            ("http://[::1]:80/", Some("[::1]")),
            ("https://bücher.example", Some("xn--bcher-kva.example")),
            ("mailto:a@example.com", None),
            ("example.com", None),
        ] {
            assert_eq!(url_site(address).as_deref(), site, "{address}");
        }
    }
}
