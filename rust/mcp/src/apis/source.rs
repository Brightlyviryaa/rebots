//! Asks a source of tools what it can do, before it is kept. Mirrors `verifyMcpInstall`,
//! `prepareApiInstall` and `prepareGraphqlInstall` in `packages/adapters/src/integrations`, and
//! `connector-source.ts` beside them.

use std::time::Duration;

use http::header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{LATE, REFUSED};
use rakazo_core::js;
use rakazo_core::messages::redaction::{redact, without_credentials};
use serde_json::{Map, json};
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout_at};

use super::settings::{Auth, Kind, address, of_api, of_server, read_headers};
use super::{Tools, graphql, openapi};
use crate::address::inspect;
use crate::answer::{Answer, text_of};
use crate::failure::{
    HTTP, PROTOCOL, REDIRECT, SENT, SETUP, TOO_LARGE, UNAUTHORIZED, is_unreachable, said, sanitize,
    setup,
};
use crate::network::Network;
use crate::remote::{Asked, Remote, Waits, header_name, header_value};
use crate::session::Session;
use crate::tools::Limits;

/// How long a tool server has to say what it can do, and an API to describe itself.
const SERVER: Duration = Duration::from_secs(30);
const DESCRIPTION: Duration = Duration::from_secs(15);
const MOST_BYTES: usize = 2_000_000;
/// As much of a failure as is looked through for what it must not repeat.
const LONGEST: usize = 10_000;

/// Where a source is, and who asks it.
pub struct Source<'a> {
    pub address: &'a str,
    pub credential: Option<&'a str>,
    pub network: Network,
}

/// A source that answered, as it is kept.
pub struct Checked {
    pub address: String,
    pub config: Map<String, serde_json::Value>,
}

/// Two headers whose names differ only in their case are one, as `new Headers` makes of them.
fn joined(
    own: impl IntoIterator<Item = (String, String)>,
    credential: Option<(String, String)>,
) -> Result<HeaderMap, Failure> {
    let mut named: Vec<(String, String)> = Vec::new();
    for (name, value) in own.into_iter().chain(credential) {
        match named.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) => *known = value,
            None => named.push((name, value)),
        }
    }
    let mut headers = HeaderMap::new();
    for (name, value) in named {
        let (name, mut value) = (header_name(&name)?, header_value(&value)?);
        if let Some(known) = headers.get(&name) {
            let both = [HeaderValue::as_bytes(known), b", ", value.as_bytes()].concat();
            value = HeaderValue::from_bytes(&both).map_err(|error| Failure::of(&error))?;
            value.set_sensitive(true);
        }
        headers.insert(name, value);
    }
    Ok(headers)
}

fn own(headers: &Map<String, serde_json::Value>) -> impl Iterator<Item = (String, String)> {
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    headers
        .iter()
        .map(move |(name, value)| (name.clone(), text(value)))
}

impl Source<'_> {
    /// What went wrong, for the person who entered the source where they can put it right. It
    /// never repeats their credential.
    fn explained(&self, failure: Failure) -> Failure {
        let theirs = [
            SETUP,
            REFUSED,
            REDIRECT,
            TOO_LARGE,
            HTTP,
            PROTOCOL,
            UNAUTHORIZED,
        ];
        if !theirs.iter().any(|name| failure.is(name)) && !is_unreachable(&failure) {
            return failure;
        }
        let secrets: Vec<String> = self.credential.map(str::to_owned).into_iter().collect();
        let text = redact(&said(&failure), &secrets);
        let text = without_credentials(js::prefix(&text, LONGEST));
        setup(sanitize(&text, &secrets)).caused_by(failure)
    }

    /// Asks for a text that describes an API.
    async fn description(&self, asked: Asked, words: &Words) -> Result<String, Failure> {
        let until = Instant::now() + DESCRIPTION;
        let place = match asked.url.port() {
            Some(port) => format!("{}:{port}", asked.url.host_str().unwrap_or_default()),
            None => asked.url.host_str().unwrap_or_default().to_owned(),
        };
        let late = || Failure::named(LATE, "The operation was aborted due to timeout");
        let remote = Remote::new(self.network.clone(), Waits::default());
        let answer = timeout_at(until, remote.ask_at(asked)).await;
        let answer = answer.map_err(|_| {
            let late = late();
            let message = format!("Could not reach {place}: {}", late.message);
            Failure::named(SENT, message).caused_by(late)
        })??;
        if !answer.is_ok() {
            let status = answer.status.as_u16();
            return Err(setup(format!("{} returned HTTP {status}", words.what)));
        }
        let text = timeout_at(until, text(answer, words.too_large)).await;
        text.map_err(|_| late())?
    }

    /// Lists the tools of a server, which has to have some.
    pub async fn server(
        &self,
        preset: &str,
        given: &Map<String, serde_json::Value>,
        limits: Limits,
    ) -> Result<Checked, Failure> {
        let mut url = address(self.address)?;
        let config = of_server(preset, given.get("auth"), given.get("headers"))?;
        config.auth.check(self.credential)?;
        let until = Instant::now() + SERVER;
        let listed = async {
            let credential = config.auth.apply(&mut url, self.credential)?;
            let headers = joined(own(&config.headers), credential)?;
            let url = inspect(self.address, &self.network).await?;
            let session = Session::of_source(url, headers, self.network.clone(), until).await?;
            session.tools_until(limits, until).await
        };
        let tools = listed.await.map_err(|failure| self.explained(failure))?;
        if tools.is_empty() {
            return Err(setup("MCP server returned no tools"));
        }
        Ok(Checked {
            address: self.address.to_owned(),
            config: config.all,
        })
    }

    /// Reads what an API can do from its OpenAPI document, or checks the operations that were
    /// entered for it.
    pub async fn rest(&self, given: &Map<String, serde_json::Value>) -> Result<Checked, Failure> {
        let auth = Auth::read(given.get("auth"))?;
        auth.check(self.credential)?;
        let headers = read_headers(given.get("headers"))?;
        let mut url = address(self.address)?;
        let is_described = |name: &str| given.get(name) == Some(&true.into());
        let found = if is_described("openApi") || is_described("openapi") {
            let credential = auth.apply(&mut url, self.credential)?;
            let accept = ("accept", "application/json, application/yaml;q=0.9");
            let accept = (accept.0.to_owned(), accept.1.to_owned());
            let sent = std::iter::once(accept).chain(own(&headers));
            let sent = joined(sent, credential);
            let imported = async {
                let mut from = url.clone();
                from.set_query(None);
                from.set_fragment(None);
                let asked = Asked {
                    headers: sent?,
                    ..Asked::get(url)
                };
                let words = Words {
                    what: "OpenAPI document",
                    too_large: super::schemas::too_large,
                };
                let text = self.description(asked, &words).await?;
                worked(move || openapi::import(&openapi::read(&text)?, &from)).await
            };
            let imported = imported.await.map_err(|failure| self.explained(failure))?;
            (imported.base, Some(imported.operations))
        } else {
            (self.address.to_owned(), given.get("operations").cloned())
        };
        let (base, operations) = found;
        let checked = inspect(&base, &self.network).await;
        checked.map_err(|failure| self.explained(failure))?;
        let config = of_api(Kind::Rest, auth, headers, operations.as_ref())?;
        Ok(Checked {
            address: base,
            config: config.all,
        })
    }

    /// Asks a GraphQL API what it can be asked.
    pub async fn graphql(
        &self,
        given: &Map<String, serde_json::Value>,
    ) -> Result<Checked, Failure> {
        let auth = Auth::read(given.get("auth"))?;
        auth.check(self.credential)?;
        let headers = read_headers(given.get("headers"))?;
        let mut url = address(self.address)?;
        let json = HeaderValue::from_static("application/json");
        let mut sent = HeaderMap::from_iter([(ACCEPT, json.clone()), (CONTENT_TYPE, json)]);
        let credential = auth.apply(&mut url, self.credential)?;
        for (name, value) in own(&headers).chain(credential) {
            let (name, value): (HeaderName, _) = (header_name(&name)?, header_value(&value)?);
            sent.insert(name, value);
        }
        let asked = async {
            inspect(self.address, &self.network).await?;
            let body = json!({
                "query": graphql::INTROSPECTION,
                "operationName": "RakazoIntrospection",
            });
            let asked = Asked::post(url, sent, body.to_string());
            let words = Words {
                what: "GraphQL introspection",
                too_large: graphql::too_large,
            };
            let text = self.description(asked, &words).await?;
            let source = self.address.to_owned();
            worked(move || graphql::import(&source, &graphql::read(&text)?)).await
        };
        let Tools { base, operations } = asked.await.map_err(|failure| self.explained(failure))?;
        let config = of_api(Kind::Graphql, auth, headers, Some(&operations))?;
        Ok(Checked {
            address: base,
            config: config.all,
        })
    }
}

/// How what goes wrong with a description is told.
struct Words {
    what: &'static str,
    too_large: fn() -> Failure,
}

async fn text(answer: Answer, too_large: fn() -> Failure) -> Result<String, Failure> {
    let length = answer.header(CONTENT_LENGTH);
    let length = length.and_then(|length| js::finite_number(&length));
    #[allow(clippy::cast_precision_loss)]
    if length.is_some_and(|length| length > MOST_BYTES as f64) {
        return Err(too_large());
    }
    let mut body = answer.body;
    let mut all = Vec::new();
    while let Some(piece) = body.next().await? {
        if all.len() + piece.len() > MOST_BYTES {
            return Err(too_large());
        }
        all.extend_from_slice(&piece);
    }
    Ok(text_of(&all))
}

/// How many descriptions are read at once. One of the largest takes a few hundred megabytes for
/// less than a second.
static READERS: Semaphore = Semaphore::const_new(4);

/// Runs what may take a while where it keeps nothing else waiting.
async fn worked(
    work: impl FnOnce() -> Result<Tools, Failure> + Send + 'static,
) -> Result<Tools, Failure> {
    let turn = READERS.acquire().await;
    let turn = turn.map_err(|error| Failure::of(&error))?;
    let done = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    });
    let done = done.await;
    done.map_err(|error| Failure::of(&error))?
}
