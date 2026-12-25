//! Reading and merging headers the way Node's HTTP server presents them.

use http::header::{self, HeaderMap, HeaderName, HeaderValue};

/// Every value of a header joined with a comma, one character per byte.
pub fn joined(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<String> {
    let mut values = headers.get_all(name).iter();
    let text = |value: &HeaderValue| {
        value
            .as_bytes()
            .iter()
            .map(|&byte| char::from(byte))
            .collect()
    };
    let mut all: String = text(values.next()?);
    for value in values {
        all.push_str(", ");
        all.push_str(&text(value));
    }
    Some(all)
}

/// Puts `from` over `into`: a name `from` carries replaces every value `into` had for it.
pub fn overlay(into: &mut HeaderMap, from: HeaderMap) {
    for name in from.keys() {
        into.remove(name);
    }
    let mut last: Option<HeaderName> = None;
    for (name, value) in from {
        // `HeaderMap` names only the first of a run of values.
        if name.is_some() {
            last = name;
        }
        if let Some(name) = &last {
            into.append(name.clone(), value);
        }
    }
}

/// Headers that describe one connection, which the proxy never passes on.
pub fn without_hop_by_hop(headers: &HeaderMap) -> HeaderMap {
    let mut kept = headers.clone();
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "transfer-encoding",
    ] {
        kept.remove(name);
    }
    kept
}

/// The caller's chain plus the hop this proxy actually saw. The API reads past that hop only when
/// it is in TRUSTED_PROXIES, so a caller's own header can never become its address.
pub fn forwarded_for(headers: &HeaderMap, peer: std::net::IpAddr) -> Option<HeaderValue> {
    let mut chain: Vec<u8> = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        if !chain.is_empty() {
            chain.extend_from_slice(b", ");
        }
        chain.extend_from_slice(value.as_bytes());
    }
    if !chain.is_empty() {
        chain.extend_from_slice(b", ");
    }
    chain.extend_from_slice(peer.to_string().as_bytes());
    HeaderValue::from_bytes(&chain).ok()
}

/// Whether the request asks to leave HTTP, as Node decides to emit `upgrade`.
pub fn wants_upgrade(headers: &HeaderMap) -> bool {
    headers.contains_key(header::UPGRADE)
        && joined(headers, header::CONNECTION).is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_the_peer_to_a_spoofed_chain() {
        let mut headers = HeaderMap::new();
        let peer = "10.0.0.9".parse().unwrap();
        assert_eq!(forwarded_for(&headers, peer).unwrap(), "10.0.0.9");
        headers.append("x-forwarded-for", HeaderValue::from_static("1.1.1.1"));
        headers.append("x-forwarded-for", HeaderValue::from_static("2.2.2.2"));
        assert_eq!(
            forwarded_for(&headers, peer).unwrap(),
            "1.1.1.1, 2.2.2.2, 10.0.0.9"
        );
    }

    #[test]
    fn overlay_replaces_a_name_and_keeps_repeats() {
        let mut base = HeaderMap::new();
        base.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        base.insert("a", HeaderValue::from_static("base"));
        let mut from = HeaderMap::new();
        from.append("a", HeaderValue::from_static("1"));
        from.append("a", HeaderValue::from_static("2"));
        overlay(&mut base, from);
        assert_eq!(joined(&base, "a").unwrap(), "1, 2");
        assert_eq!(base["x-frame-options"], "SAMEORIGIN");
    }
}
