//! Serenity, a brain that is an MCP server. Mirrors
//! `packages/adapters/src/providers/memory/serenity`.

use std::net::IpAddr;

use futures_util::future::{BoxFuture, FutureExt};
use http::HeaderValue;
use http::header::{ACCEPT, RETRY_AFTER, USER_AGENT};
use rakazo_core::egress::{Proxies, resolve};
use rakazo_core::failure::Failure;
use rakazo_core::hosts::{
    address, is_blocked_hostname, is_cloud_metadata_address, is_localhost_or_loopback_ip,
    is_non_public_ip,
};
use rakazo_core::js::{length, trim};
use rakazo_core::upstream::{HttpClient, client};
use rakazo_mcp::address::host_of;
use rakazo_mcp::answer::Answer;
use rakazo_mcp::failure::{lookup_failed, said, sanitize};
use rakazo_mcp::fetcher::Sends;
use rakazo_mcp::remote::{Asked, Remote, Waits, place, send};
use rakazo_mcp::session::Session;
use tokio::time::Instant;
use url::Url;

use crate::http::{bearer, within};
use crate::place::{is_base, needs_operator};
use crate::{Outside, Prepared, Service, TRUST, Values, Work, is, required, trimmed, values};

/// For everything that one connection does.
const LIMIT: u64 = 15;
const BLOCKED: &str = "Serenity endpoint targets a blocked address.";
const UNRESOLVED: &str = "Serenity endpoint did not resolve to an address.";
const REDIRECT: &str = "Serenity MCP redirects are not permitted; configure the final URL.";

pub struct Serenity;

/// Reads an endpoint, which ends in `/mcp` whether that was given or not.
fn endpoint(given: &str) -> Result<Url, Failure> {
    let url = Url::parse(given);
    let mut url =
        url.map_err(|_| Failure::new("Serenity endpoint must be a valid HTTP(S) URL."))?;
    let refused = |message: &str| Err(Failure::new(message));
    if !is_base(&url) {
        return refused(
            "Serenity endpoint must use HTTP(S) without credentials, a query, or a fragment.",
        );
    }
    let host = host_of(&url);
    if is_cloud_metadata_address(host) {
        return refused(BLOCKED);
    }
    // The token would be readable on the way.
    if url.scheme() == "http" && !is_localhost_or_loopback_ip(host) {
        return refused(
            "Serenity HTTP endpoints are limited to loopback (localhost / 127.0.0.1 / ::1); use HTTPS for LAN or public hosts.",
        );
    }
    let path = url.path().trim_end_matches('/');
    let path = match path.ends_with("/mcp") {
        true => path.to_owned(),
        false => format!("{path}/mcp"),
    };
    url.set_path(&path);
    Ok(url)
}

/// Whether an endpoint is on this network by its address alone.
fn is_near(url: &Url) -> bool {
    let host = host_of(url);
    is_localhost_or_loopback_ip(host)
        || is_blocked_hostname(host)
        || address(host).map_or(url.scheme() == "http", is_non_public_ip)
}

/// Whether an endpoint is on this network by what its name leads to.
async fn leads_near(url: &Url) -> Result<bool, Failure> {
    if is_near(url) {
        return Ok(true);
    }
    let host = host_of(url);
    let addresses = match address(host) {
        Some(address) => vec![address],
        None => look_up(host).await?,
    };
    if addresses.is_empty() {
        return Err(Failure::new(UNRESOLVED));
    }
    if addresses.iter().any(is_blocked) {
        return Err(Failure::new(BLOCKED));
    }
    Ok(addresses.into_iter().any(is_non_public_ip))
}

async fn look_up(host: &str) -> Result<Vec<IpAddr>, Failure> {
    let found = resolve(host).await;
    found.map_err(|error| lookup_failed(host, &error))
}

fn is_blocked(address: &IpAddr) -> bool {
    is_cloud_metadata_address(&address.to_string())
}

/// Lets through only what a name on this network may lead to.
fn near_only(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    if addresses.is_empty() {
        Err(UNRESOLVED)
    } else if addresses.iter().any(is_blocked) {
        Err(BLOCKED)
    } else if !addresses.iter().copied().all(is_non_public_ip) {
        Err("Serenity endpoint no longer resolves to a private address.")
    } else {
        Ok(())
    }
}

/// How the requests of a session go out.
enum Way {
    Public(Box<Remote>),
    /// A name on this network, which has to stay on it.
    Near(HttpClient),
    /// An address, which needs no DNS.
    Plain(HttpClient),
}

impl Way {
    async fn ask(&self, mut asked: Asked) -> Result<Answer, Failure> {
        let (client, wrapped) = match self {
            Self::Public(remote) => return remote.ask_at(asked).await,
            Self::Near(client) => {
                let host = host_of(&asked.url);
                near_only(host, &look_up(host).await?).map_err(Failure::new)?;
                (client, true)
            }
            Self::Plain(client) => (client, false),
        };
        let agent = HeaderValue::from_static(if wrapped { "undici" } else { "node" });
        asked.headers.entry(USER_AGENT).or_insert(agent);
        let host = place(&asked.url);
        let answer = send(client, asked, Waits::default()).await;
        let answer = answer.map_err(|unanswered| match &unanswered.refused {
            Some(refused) => (**refused).clone(),
            None => unanswered.failure(),
        });
        let answer = answer.and_then(|answer| match answer.status.is_redirection() {
            true => Err(Failure::new(REDIRECT)),
            false => Ok(answer),
        });
        answer.map_err(|failure| match wrapped {
            true => Failure::new(format!("Could not reach {host}: {failure}")).caused_by(failure),
            false => failure,
        })
    }
}

impl Sends for Way {
    fn send(&self, asked: Asked) -> BoxFuture<'_, Result<Answer, Failure>> {
        let asked = async {
            let answer = self.ask(asked).await?;
            if answer.status.as_u16() != 429 {
                return Ok(answer);
            }
            let after = answer.header(RETRY_AFTER).unwrap_or_default();
            let after = trim(&after);
            let is_count = after.bytes().all(|byte| byte.is_ascii_digit());
            Err(Failure::new(match after {
                "" => "Serenity rate limit reached; retry shortly.".into(),
                _ if is_count => format!("Serenity rate limit reached; retry after {after}s."),
                _ => format!("Serenity rate limit reached; retry after {after}."),
            }))
        };
        asked.boxed()
    }
}

struct Connection<'a> {
    url: Url,
    token: &'a str,
    near: bool,
}

impl Connection<'_> {
    fn way(&self, outside: &Outside) -> Way {
        let network = &outside.network;
        if !self.near && !is_near(&self.url) {
            let mut network = network.clone();
            network.allow_private = false;
            return Way::Public(Remote::new(network, Waits::default()).into());
        }
        if address(host_of(&self.url)).is_some() {
            return Way::Plain(outside.plain.clone());
        }
        let connector = network.trust.connector(Proxies::default(), Some(near_only));
        Way::Near(client(connector))
    }

    async fn open(&self, outside: &Outside, until: Instant) -> Result<Session, Failure> {
        let mut headers = bearer(self.token)?;
        let accepted = HeaderValue::from_static("application/json, text/event-stream");
        headers.insert(ACCEPT, accepted);
        let (way, network) = (self.way(outside), outside.network.clone());
        Session::over(Box::new(way), self.url.clone(), &headers, network, until).await
    }

    /// Checks that the server has the tools that memory needs.
    async fn try_out(&self, outside: &Outside, writes: bool) -> Result<(), Failure> {
        let until = within(LIMIT);
        let session = self.open(outside, until).await?;
        let names = session.tool_names(until).await;
        session.end().await;
        let names = names?;
        let wanted: &[&str] = match writes {
            true => &["recall", "remember", "forget"],
            false => &["recall"],
        };
        match wanted
            .iter()
            .find(|tool| !names.iter().any(|name| name == *tool))
        {
            Some(tool) => {
                let message = format!("Serenity MCP is missing the \"{tool}\" tool.");
                Err(Failure::new(message))
            }
            None => Ok(()),
        }
    }
}

/// The settings with the endpoint written out, and whether it is on this network.
async fn classify(mut settings: Values) -> Result<Values, Failure> {
    let url = endpoint(required(&settings, "endpoint")?)?;
    let near = leads_near(&url).await?;
    settings.insert("endpoint".into(), url.into());
    match near {
        true => settings.insert(TRUST.into(), "private".into()),
        false => settings.shift_remove(TRUST),
    };
    Ok(settings)
}

async fn prepare(
    settings: &Values,
    credentials: &Values,
    outside: &Outside,
) -> Result<Prepared, Failure> {
    let settings = classify(settings.clone()).await?;
    let url = endpoint(required(&settings, "endpoint")?)?;
    let near = is(&settings, TRUST, "private");
    // It may have moved onto this network since it was classified.
    if near && !outside.network.allow_private {
        let host = url.host_str().unwrap_or_default();
        return Err(needs_operator(host, &outside.network));
    }
    let token = required(credentials, "token")?;
    if length(token) < 8 {
        return Err(Failure::new("token must contain at least 8 characters"));
    }
    let writes = match settings.get("allowWrites").map(String::as_str) {
        None | Some("" | "false" | "0") => false,
        Some("true" | "1") => true,
        Some(given) => {
            let message = format!("expected boolean setting, got \"{given}\"");
            return Err(Failure::new(message));
        }
    };
    let connection = Connection { url, token, near };
    let tried = connection.try_out(outside, writes).await;
    tried.map_err(|failure| {
        let detail = sanitize(&said(&failure), &[token.to_owned()]);
        Failure::new(format!("Serenity is unreachable: {detail}"))
    })?;
    let label = trimmed(&settings, "brainLabel");
    Ok(Prepared {
        settings: values([
            ("endpoint", Some(connection.url.as_str())),
            ("allowWrites", Some(if writes { "true" } else { "false" })),
            (TRUST, near.then_some("private")),
            ("brainLabel", (!label.is_empty()).then_some(label)),
        ]),
        credentials: values([("token", Some(token))]),
    })
}

impl Service for Serenity {
    fn label(&self, settings: &Values) -> String {
        let endpoint = settings.get("endpoint").map(String::as_str);
        let name = match trimmed(settings, "brainLabel") {
            "" => endpoint.unwrap_or("Serenity"),
            label => label,
        };
        let does = match is(settings, "allowWrites", "true") {
            true => "read/write",
            false => "recall only",
        };
        format!("{name}, {does}")
    }

    fn target(&self, settings: &Values) -> Result<String, Failure> {
        let given = trimmed(settings, "endpoint");
        Ok(match endpoint(given) {
            Ok(url) => url.into(),
            Err(_) => given.into(),
        })
    }

    fn needs_operator(&self, settings: &Values) -> bool {
        is(settings, TRUST, "private")
            || endpoint(trimmed(settings, "endpoint")).is_ok_and(|url| is_near(&url))
    }

    fn classify<'a>(&'a self, settings: Values, _: &'a Outside) -> Work<'a, Values> {
        classify(settings).boxed()
    }

    fn prepare<'a>(
        &'a self,
        settings: &'a Values,
        credentials: &'a Values,
        outside: &'a Outside,
    ) -> Work<'a, Prepared> {
        prepare(settings, credentials, outside).boxed()
    }
}
