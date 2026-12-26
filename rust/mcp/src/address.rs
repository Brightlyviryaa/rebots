//! Which addresses a tool server may be on. Mirrors `packages/adapters/src/mcp/remote-mcp.ts`.

use std::net::IpAddr;

use rakazo_core::egress::resolve;
use rakazo_core::failure::Failure;
use rakazo_core::hosts::{
    address, is_cloud_metadata_host, is_internal_hostname, is_link_local_address,
    is_localhost_or_loopback_ip, is_loopback_address, is_loopback_host, is_non_public_ip,
};
use url::Url;

use crate::failure::{lookup_failed, refused, setup, wrong_address};
use crate::network::Network;

const PRIVATE: &str = "Connector URL resolves to a private address";
/// What a proxy that answers names itself gives out in their place.
const STAND_IN: &str = "Connector URL resolves to a private address. Answers in 198.18.0.0/15 usually come from a proxy's Fake-IP DNS; set it to return real addresses.";
const HINT: &str = " Set MCP_ALLOW_PRIVATE_ENDPOINT=true on the API and worker to allow it.";

/// A URL's host as an address or a name, without the brackets of IPv6.
pub fn host_of(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.trim_start_matches('[').trim_end_matches(']')
}

pub fn is_loopback_http(url: &Url) -> bool {
    url.scheme() == "http" && is_localhost_or_loopback_ip(host_of(url))
}

/// Link-local holds cloud metadata, so no setting opens it.
fn is_never_allowed(address: &IpAddr) -> bool {
    let address = address.to_string();
    is_cloud_metadata_host(&address) || is_link_local_address(&address)
}

/// Lets through only what anybody can reach.
pub fn public_only(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    let is_stand_in = |address: &IpAddr| match address {
        IpAddr::V4(address) => matches!(address.octets(), [198, 18 | 19, ..]),
        IpAddr::V6(_) => false,
    };
    if !addresses.is_empty() && !addresses.iter().copied().any(is_non_public_ip) {
        return Ok(());
    }
    Err(if addresses.iter().any(is_stand_in) {
        STAND_IN
    } else {
        PRIVATE
    })
}

/// Also lets through the operator's own network, but no name that is on both sides of its edge.
fn unmixed(addresses: &[IpAddr]) -> Result<(), &'static str> {
    let near = addresses.iter().copied().filter(|it| is_non_public_ip(*it));
    let near = near.count();
    if addresses.is_empty()
        || addresses.iter().any(is_never_allowed)
        || (near > 0 && near < addresses.len())
    {
        return Err(PRIVATE);
    }
    Ok(())
}

/// As [`unmixed`], where a name for this machine has to mean this machine.
pub fn own_network(host: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    if !is_localhost_or_loopback_ip(host) {
        return unmixed(addresses);
    }
    let is_here = |address: &IpAddr| is_loopback_address(&address.to_string());
    if addresses.is_empty() || !addresses.iter().all(is_here) {
        return Err(PRIVATE);
    }
    Ok(())
}

/// A local name, or an address nobody outside can reach.
pub fn is_private_host(host: &str) -> bool {
    is_internal_hostname(host) || address(host).is_some_and(is_non_public_ip)
}

/// Reads an address that a tool server is, or that one points to, and refuses one that must not
/// be asked. A refusal of a private host is recorded.
pub async fn inspect(value: &str, network: &Network) -> Result<Url, Failure> {
    let url = Url::parse(value).map_err(|_| setup("Connector URL is invalid"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(setup("Connector URL must use HTTPS"));
    }
    if !url.username().is_empty() || url.password().is_some_and(|word| !word.is_empty()) {
        return Err(setup("Connector URL must not contain credentials"));
    }
    if url.fragment().is_some_and(|fragment| !fragment.is_empty()) {
        return Err(setup("Connector URL must not contain a fragment"));
    }
    let host = host_of(&url).to_owned();
    let refuse = |reason: &str| {
        let failure = refused(&host, reason);
        (network.refused)(&failure);
        failure
    };
    if is_cloud_metadata_host(&host) {
        return Err(refuse("Connector URL targets a private host"));
    }
    let is_plain = url.scheme() == "http";
    let is_private = is_private_host(&host);
    let literal = address(&host);
    // Names the setting only where it surely helps: a name that looks private may be public.
    let helps = match &literal {
        Some(address) => !is_never_allowed(address),
        None => is_plain && is_localhost_or_loopback_ip(&host),
    };
    let hint = if is_private && helps { HINT } else { "" };
    let ending = |text: &str| match hint {
        "" => text.to_owned(),
        hint => format!("{text}.{hint}"),
    };
    if !network.allow_private {
        if is_plain {
            return Err(setup(ending("Connector URL must use HTTPS")));
        }
        if is_private {
            return Err(refuse(&ending("Connector URL targets a private host")));
        }
    }
    if is_plain && is_localhost_or_loopback_ip(&host) {
        return Ok(url);
    }
    let addresses = match literal {
        Some(address) => vec![address],
        None => resolve(&host)
            .await
            .map_err(|error| lookup_failed(&host, &error))?,
    };
    let checked = if network.allow_private {
        unmixed(&addresses)
    } else {
        public_only(&host, &addresses)
    };
    checked.map_err(&refuse)?;
    if is_plain && !addresses.iter().copied().all(is_non_public_ip) {
        return Err(setup("Connector URL must use HTTPS"));
    }
    Ok(url)
}

/// What an address may be, beside HTTPS.
#[derive(Clone, Copy, Default)]
pub struct Allowed {
    pub local_http: bool,
    pub private: bool,
    pub length: usize,
}

const LONGEST: usize = 2_048;

impl Allowed {
    pub fn new(private: bool) -> Self {
        Self {
            local_http: false,
            private,
            length: LONGEST,
        }
    }
}

/// Reads an address by its form alone.
pub fn valid(value: &str, allowed: Allowed) -> Result<Url, Failure> {
    let url = Url::parse(value).map_err(|_| wrong_address())?;
    if url.as_str().len() > allowed.length {
        let length = allowed.length;
        return Err(Failure::new(format!("MCP URL exceeds {length} characters")));
    }
    let is_given = |part: Option<&str>| part.is_some_and(|part| !part.is_empty());
    if !url.username().is_empty() || is_given(url.password()) || is_given(url.fragment()) {
        let message = "MCP URL must not contain credentials or a fragment";
        return Err(Failure::new(message));
    }
    let is_plain = url.scheme() == "http";
    let local = allowed.local_http && is_localhost_or_loopback_ip(host_of(&url));
    if url.scheme() != "https" && !(is_plain && (local || allowed.private)) {
        return Err(Failure::new("MCP remote URL must use HTTPS"));
    }
    Ok(url)
}

/// Whether a person signs in on this machine, which only this machine can receive.
pub fn is_on_this_machine(url: &Url) -> bool {
    is_loopback_host(host_of(url))
}
