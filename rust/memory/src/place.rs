//! Where a server that a member runs may be, and how it is asked there. Mirrors
//! `packages/adapters/src/network/local-service-endpoint.ts`.

use std::net::IpAddr;
use std::time::Duration;

use rakazo_core::egress::resolve;
use rakazo_core::failure::Failure;
use rakazo_core::hosts::{
    address, is_cloud_metadata_address, is_cloud_metadata_host, is_link_local_address,
    is_localhost_or_loopback_ip, is_non_public_ip, normalize,
};
use rakazo_core::js::trim;
use rakazo_mcp::address::is_private_host;
use rakazo_mcp::failure::{refused, wrong_address};
use rakazo_mcp::network::Network;
use tokio::time::{Instant, timeout_at};
use url::Url;

use crate::{NEEDS_OPERATOR, TRUST, Values, is, trimmed};

const LOOKUP: Duration = Duration::from_secs(10);
const BLOCKED: &str = "Local mode cannot target a blocked address.";
const UNRESOLVED: &str = "Memory base URL did not resolve to an address.";

/// How a request reaches its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// An address of the service itself, or one of this network that needs no DNS.
    Plain,
    /// One that everybody can reach, which it has to stay.
    Public,
    /// A name on this network, which has to stay on it.
    Near,
}

/// A base URL is the start of addresses: no credentials, no query, no fragment.
pub fn base(value: &str) -> Result<Url, Failure> {
    let url = Url::parse(value).map_err(|_| wrong_address())?;
    if is_base(&url) {
        return Ok(url);
    }
    let message = "Memory base URL must use HTTP(S) without credentials, a query, or a fragment.";
    Err(Failure::new(message))
}

/// An empty query or fragment would still swallow what is added to the address.
pub fn is_base(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && !url.as_str().contains(['?', '#'])
}

fn host(url: &Url) -> String {
    normalize(url.host_str().unwrap_or_default())
}

/// Records that a host must not be asked.
pub fn refuse(network: &Network, failure: Failure) -> Failure {
    (network.refused)(&failure);
    failure
}

fn blocked(host: &str, network: &Network) -> Failure {
    refuse(network, refused(host, BLOCKED))
}

/// Refuses what needs no DNS to be refused: names of cloud metadata and link-local addresses.
pub fn check(value: &str, network: &Network) -> Result<Url, Failure> {
    let url = base(value)?;
    let host = host(&url);
    if is_cloud_metadata_host(&host) || is_link_local_address(&host) {
        return Err(blocked(&host, network));
    }
    Ok(url)
}

/// Finds out by its addresses where a server is, never by its name alone.
async fn classify(value: &str, network: &Network, until: Option<Instant>) -> Result<Way, Failure> {
    let url = check(value, network)?;
    let host = host(&url);
    if is_localhost_or_loopback_ip(&host) {
        return Ok(Way::Plain);
    }
    let literal = address(&host);
    let addresses = match literal {
        Some(address) => vec![address],
        None => {
            let until = until.unwrap_or_else(|| Instant::now() + LOOKUP);
            let found = timeout_at(until, resolve(&host)).await;
            let found = found.ok().and_then(Result::ok).unwrap_or_default();
            if found.is_empty() {
                return Err(Failure::new(UNRESOLVED));
            }
            found
        }
    };
    let is_blocked = |address: &IpAddr| {
        let address = address.to_string();
        is_cloud_metadata_address(&address) || is_link_local_address(&address)
    };
    if addresses.iter().any(is_blocked) {
        return Err(blocked(&host, network));
    }
    let near = addresses.iter().copied().filter(|it| is_non_public_ip(*it));
    let near = near.count();
    if near == 0 && !is_private_host(&host) {
        return match url.scheme() {
            "https" => Ok(Way::Public),
            _ => Err(Failure::new("A public memory base URL must use HTTPS.")),
        };
    }
    if near < addresses.len() {
        let reason = "Local mode requires a loopback or private-network address.";
        return Err(refuse(network, refused(&host, reason)));
    }
    Ok(match literal {
        Some(_) => Way::Plain,
        None => Way::Near,
    })
}

/// The failure where a server is on this network and its operator did not allow that.
pub fn needs_operator(host: &str, network: &Network) -> Failure {
    let message = "This memory provider endpoint requires operator authorization.";
    refuse(
        network,
        Failure::named(NEEDS_OPERATOR, message).with_code(host),
    )
}

/// How a server may be asked now.
pub async fn way(value: &str, network: &Network, until: Option<Instant>) -> Result<Way, Failure> {
    let way = classify(value, network, until).await?;
    if way != Way::Public && !network.allow_private {
        return Err(needs_operator(&host(&base(value)?), network));
    }
    Ok(way)
}

/// What is saved of the way, so that later requests take the same one.
pub fn saved(way: Way) -> Option<&'static str> {
    (way == Way::Public).then_some("public")
}

pub fn is_public(settings: &Values) -> bool {
    is(settings, TRUST, "public")
}

/// Notes in the settings of a server that a member runs whether everybody can reach it.
pub async fn classified(mut settings: Values, network: &Network) -> Result<Values, Failure> {
    settings.shift_remove(TRUST);
    let address = trimmed(&settings, "baseUrl");
    if is(&settings, "mode", "local") && !address.is_empty() {
        let way = classify(address, network, None).await?;
        if let Some(trust) = saved(way) {
            settings.insert(TRUST.into(), trust.into());
        }
    }
    Ok(settings)
}

/// How a connection to a server that a member runs is named.
pub fn own_label(settings: &Values) -> String {
    format!("Self-hosted ({})", shown(settings))
}

/// The base URL as it is shown.
pub fn shown(settings: &Values) -> &str {
    let address = settings.get("baseUrl");
    address.map(String::as_str).unwrap_or("undefined")
}

/// The cloud, or the base URL of a server that a member runs.
pub fn target(settings: &Values, usual: Option<&str>) -> String {
    let mode = settings.get("mode").map(String::as_str).or(usual);
    match mode {
        Some("cloud") => "cloud".into(),
        mode => format!("{} {}", mode.unwrap_or_default(), start(settings)),
    }
}

/// The base URL without the slashes at its end, which name the same server.
pub fn start(settings: &Values) -> &str {
    trimmed(settings, "baseUrl").trim_end_matches('/')
}

/// The mode of a provider that has always been asked in the cloud where it names none.
pub fn is_own(settings: &Values, usual: Option<&str>) -> Result<bool, Failure> {
    match settings.get("mode").map(String::as_str).or(usual) {
        Some("cloud") => Ok(false),
        Some("local") => Ok(true),
        _ => Err(Failure::new("mode must be cloud or local")),
    }
}

/// Whether the operator has to allow it. Any mode that is not known counts as a server here.
pub fn needs_leave(settings: &Values) -> bool {
    match settings.get("mode").map(String::as_str) {
        None | Some("cloud") => false,
        Some("local") => !is_public(settings),
        Some(_) => true,
    }
}

/// The address of a server that a member runs, which is not that of the cloud.
pub fn own(
    settings: &Values,
    cloud: &str,
    name: &str,
    network: &Network,
) -> Result<String, Failure> {
    let address = crate::required(settings, "baseUrl")?;
    if base(address)?.origin().ascii_serialization() == cloud {
        let message = format!("Local mode cannot use the {name} Cloud URL.");
        return Err(Failure::new(message));
    }
    check(address, network)?;
    Ok(trim(address).to_owned())
}
