//! One classifier for local, private and non-public hosts, as in
//! `packages/contracts/src/clients/network-host.ts`.
//!
//! Address predicates take an IP literal; host predicates also classify names. Allow predicates
//! match names exactly, because some resolvers send `localhost.` to DNS. Block predicates strip
//! one trailing dot so that form cannot slip past them.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Url;

type Ranges = &'static [(Ipv4Addr, u32)];

pub const METADATA_NAMES: [&str; 2] = ["metadata.google.internal", "metadata.goog"];
pub const METADATA_IPV4: [Ipv4Addr; 3] = [
    Ipv4Addr::new(169, 254, 169, 254),
    Ipv4Addr::new(169, 254, 170, 2),
    Ipv4Addr::new(100, 100, 100, 200),
];
/// AWS IMDS over IPv6, `fd00:ec2::254`.
pub const METADATA_IPV6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

/// The ranges of RFC 6890 that are not globally reachable. Documentation ranges are left out:
/// nothing routes them, and tests use them as public.
const NON_PUBLIC: Ranges = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

const DOCUMENTATION: Ranges = &[
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
];

/// What a person's own network uses, with Tailscale's shared range.
pub const PRIVATE: Ranges = &[
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
];

fn within(address: Ipv4Addr, ranges: Ranges) -> bool {
    ranges.iter().any(|(network, prefix)| {
        let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
        address.to_bits() & mask == network.to_bits()
    })
}

/// Lowercase and without the brackets of an IPv6 address in a URL.
fn canonical(host: &str) -> Cow<'_, str> {
    let host = host.strip_prefix('[').unwrap_or(host);
    let host = host.strip_suffix(']').unwrap_or(host);
    if host.chars().any(char::is_uppercase) {
        Cow::Owned(host.to_lowercase())
    } else {
        Cow::Borrowed(host)
    }
}

/// Lowercase, unbracketed, and without one trailing dot.
pub fn normalize(host: &str) -> String {
    let host = canonical(host);
    host.strip_suffix('.').unwrap_or(&host).into()
}

/// The address an IP literal names. An IPv6 zone does not change what kind it is.
pub fn address(host: &str) -> Option<IpAddr> {
    let host = canonical(host);
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return Some(address.into());
    }
    let address = match host.split_once('%') {
        None => &host,
        Some((address, zone)) => {
            let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte);
            if zone.is_empty() || !zone.bytes().all(allowed) {
                return None;
            }
            address
        }
    };
    address.parse::<Ipv6Addr>().ok().map(IpAddr::V6)
}

fn low(address: Ipv6Addr) -> Ipv4Addr {
    let [.., a, b, c, d] = address.octets();
    Ipv4Addr::new(a, b, c, d)
}

/// The IPv4 destination an IPv6 address carries.
fn embedded(address: Ipv6Addr) -> Option<Ipv4Addr> {
    match address.segments() {
        [0, 0, 0, 0, 0, 0xffff | 0, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] => Some(low(address)),
        // 6to4 keeps it in the next 32 bits.
        [0x2002, high, low, ..] => {
            Some(Ipv4Addr::from_bits(u32::from(high) << 16 | u32::from(low)))
        }
        _ => None,
    }
}

/// 127.0.0.0/8, `::1`, and their IPv4-mapped forms.
pub fn is_loopback_address(host: &str) -> bool {
    match address(host) {
        Some(IpAddr::V4(address)) => address.is_loopback(),
        Some(IpAddr::V6(address)) => match address.to_ipv4_mapped() {
            Some(mapped) => mapped.is_loopback(),
            None => address.is_loopback(),
        },
        None => false,
    }
}

/// 169.254.0.0/16 and fe80::/10, with IPv4 embedded in IPv6.
pub fn is_link_local_address(host: &str) -> bool {
    match address(host) {
        Some(IpAddr::V4(address)) => address.is_link_local(),
        Some(IpAddr::V6(address)) => match embedded(address) {
            Some(embedded) => embedded.is_link_local(),
            None => address.is_unicast_link_local(),
        },
        None => false,
    }
}

fn is_metadata(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => METADATA_IPV4.contains(&address),
        IpAddr::V6(address) => {
            address == METADATA_IPV6
                || embedded(address).is_some_and(|address| METADATA_IPV4.contains(&address))
        }
    }
}

/// Whether an address is anything but globally reachable. This is the boundary against requests
/// into the server's own network.
pub fn is_non_public_ip(address: IpAddr) -> bool {
    let address = match address {
        IpAddr::V4(address) => return within(address, NON_PUBLIC),
        IpAddr::V6(address) => address,
    };
    let reserved = match address.segments() {
        // Unspecified and loopback.
        [0, 0, 0, 0, 0, 0, 0, 0 | 1] => true,
        // Local-use NAT64, whose prefix length varies.
        [0x64, 0xff9b, 1, ..] => true,
        // Discard-only.
        [0x100, 0, 0, 0, ..] => true,
        // IETF assignments, with Teredo and benchmarking.
        [0x2001, second, ..] if second < 0x200 => true,
        // Multicast, link-local with the old site-local, and unique local.
        [first, ..] => first >> 8 == 0xff || first & 0xff80 == 0xfe80 || first & 0xfe00 == 0xfc00,
    };
    reserved || embedded(address).is_some_and(|address| within(address, NON_PUBLIC))
}

/// As [`is_non_public_ip`]; what is not an IP literal counts as non-public.
pub fn is_non_public_address(host: &str) -> bool {
    address(host).is_none_or(is_non_public_ip)
}

/// Addresses reserved for documentation, with IPv4 embedded in IPv6.
pub fn is_documentation_address(host: &str) -> bool {
    match address(host) {
        Some(IpAddr::V4(address)) => within(address, DOCUMENTATION),
        Some(IpAddr::V6(address)) => match address.segments() {
            [0x2001, 0xdb8, ..] | [0x3fff, 0..0x1000, ..] => true,
            _ => embedded(address).is_some_and(|address| within(address, DOCUMENTATION)),
        },
        None => false,
    }
}

/// An address on the person's own network. Link-local and metadata addresses are not, and neither
/// is IPv4 written as IPv6, so the list does not grow a second spelling of each address.
pub fn is_private_network_address(host: &str) -> bool {
    match address(host) {
        Some(address) if is_metadata(address) => false,
        Some(IpAddr::V4(address)) => within(address, PRIVATE),
        Some(IpAddr::V6(address)) => address.is_loopback() || address.is_unique_local(),
        None => false,
    }
}

/// `localhost`, 127.0.0.0/8 or `::1`: hosts that reach this machine without asking DNS.
pub fn is_localhost_or_loopback_ip(host: &str) -> bool {
    canonical(host) == "localhost"
        || match address(host) {
            Some(IpAddr::V4(address)) => address.is_loopback(),
            Some(IpAddr::V6(address)) => address.is_loopback(),
            None => false,
        }
}

/// This machine, with `*.localhost` (RFC 6761).
pub fn is_loopback_host(host: &str) -> bool {
    is_localhost_or_loopback_ip(host) || canonical(host).ends_with(".localhost")
}

/// This machine or the person's network, where plain HTTP to their own server is acceptable.
pub fn is_private_network_host(host: &str) -> bool {
    is_loopback_host(host)
        || canonical(host).ends_with(".local")
        || is_private_network_address(host)
}

/// Names reserved for local or internal use.
pub fn is_internal_hostname(host: &str) -> bool {
    let host = normalize(host);
    host == "localhost"
        || [".localhost", ".local", ".internal"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

/// Metadata names and addresses, which must never become a request target.
pub fn is_cloud_metadata_host(host: &str) -> bool {
    let host = normalize(host);
    METADATA_NAMES.contains(&host.as_str()) || address(&host).is_some_and(is_metadata)
}

/// As [`is_cloud_metadata_host`], for addresses alone.
pub fn is_cloud_metadata_address(host: &str) -> bool {
    address(host).is_some_and(is_metadata)
}

pub fn is_blocked_hostname(host: &str) -> bool {
    let host = normalize(host);
    is_internal_hostname(&host)
        || is_cloud_metadata_host(&host)
        || address(&host).is_some_and(is_non_public_ip)
}

/// The origin, when it is HTTPS or this machine's HTTP.
pub fn secure_http_origin(value: &str) -> Option<String> {
    let url = Url::parse(value).ok()?;
    let host = url.host_str().unwrap_or_default();
    let secure = url.scheme() == "https" || (url.scheme() == "http" && is_loopback_host(host));
    secure.then(|| url.origin().ascii_serialization())
}
