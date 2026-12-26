//! What may be sent where: the requests of one connection to a tool server and to those who sign
//! people in to it. Mirrors `secureFetch` and what is laid over it in
//! `packages/adapters/src/mcp/{mcp-transport,oauth/mcp-oauth-network}.ts`.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt};
use http::header::PROXY_AUTHORIZATION;
use http::header::{ACCEPT, AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue};
use http::{Method, StatusCode};
use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use serde_json::Value;
use tokio::time::timeout;
use url::{Origin, Url};

use crate::address::{Allowed, is_loopback_http, valid};
use crate::answer::{Answer, EVENTS, header};
use crate::challenge::Challenge;
use crate::network::Network;
use crate::oauth::rejection::{self, Rejection};
use crate::remote::{Asked, Remote, Waits, header_name, header_value};
use crate::request_mode::VERSION;

/// How long a host that may be unreachable gets before its copy is asked.
const FIRST_ATTEMPT: Duration = Duration::from_secs(4);

/// More than the requests of one sign-in can fail with.
const MOST_FAILURES: usize = 64;

/// Headers that a request may always carry.
const USUAL: [&str; 4] = ["accept", "content-type", "authorization", "user-agent"];

/// Whether a header is one of the protocol's, which only the tool server itself gets.
fn is_of_protocol(name: &str) -> bool {
    matches!(
        name,
        "mcp-session-id" | "mcp-protocol-version" | "mcp-method" | "mcp-name" | "last-event-id"
    ) || name.starts_with("mcp-param-")
}

/// Where a request to sign in failed, for telling a server that registers no clients apart.
#[derive(Clone, Debug)]
pub struct Failed {
    pub url: Url,
    pub method: Method,
    pub status: u16,
    /// The server said that it registers no client like this one.
    pub registers_none: bool,
}

/// What the servers of a sign-in answered.
#[derive(Default)]
pub struct Told {
    /// The last refusal in OAuth's own form.
    pub refusal: Option<Rejection>,
    pub last_failed: bool,
    /// The refusal of the last answer, which an earlier one must not explain.
    pub last: Option<Rejection>,
    pub request: Option<Failed>,
    /// The failures that were no answers, each once.
    pub unanswered: Vec<Failure>,
}

/// What a [`Fetcher`] does beside sending.
#[derive(Clone, Copy, Default)]
pub struct Options {
    pub waits: Waits,
    /// Whether the person's own headers may go to a server on this machine without encryption.
    pub local_credentials: bool,
    /// Whether a page that another host does not give is asked of the tool server's own.
    pub falls_back: bool,
    /// Whether to note that the tool server asks for a sign-in.
    pub notes_challenges: bool,
    /// Whether to keep what the servers of a sign-in answer.
    pub listens: bool,
}

/// Sends the requests of a session in a way of its own, which has to check where they go. Such a
/// server has no sign-in, and its headers were read from one list that holds all of them.
pub trait Sends: Send + Sync {
    fn send(&self, asked: Asked) -> BoxFuture<'_, Result<Answer, Failure>>;
}

/// Asks each address that its network lets through, and follows an answer on the same site.
impl Sends for Remote {
    fn send(&self, asked: Asked) -> BoxFuture<'_, Result<Answer, Failure>> {
        self.ask(asked, |_| Ok(())).boxed()
    }
}

pub struct Fetcher {
    resource: Url,
    /// The headers the person gave for the server.
    given: Vec<(HeaderName, HeaderValue)>,
    remote: Remote,
    /// What sends in its place.
    own: Option<Box<dyn Sends>>,
    options: Options,
    told: Mutex<Told>,
}

impl Fetcher {
    pub fn new(
        resource: Url,
        headers: &[(String, String)],
        network: Network,
        options: Options,
    ) -> Result<Self, Failure> {
        let mut given: Vec<(HeaderName, HeaderValue)> = Vec::new();
        for (name, value) in headers {
            let (name, value) = (header_name(name)?, header_value(value)?);
            given.retain(|(own, _)| *own != name);
            given.push((name, value));
        }
        Ok(Self {
            resource,
            given,
            remote: Remote::new(network, options.waits),
            own: None,
            options,
            told: Mutex::default(),
        })
    }

    /// For requests that are sent in a way of their own.
    pub fn over(own: Box<dyn Sends>, resource: Url, headers: &HeaderMap, network: Network) -> Self {
        let options = Options::default();
        let headers = headers.iter();
        Self {
            resource,
            given: headers
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            remote: Remote::new(network, options.waits),
            own: Some(own),
            options,
            told: Mutex::default(),
        }
    }

    /// The tool server's address.
    pub fn resource(&self) -> &Url {
        &self.resource
    }

    pub fn network(&self) -> &Network {
        self.remote.network()
    }

    /// The person's own headers, which each request to the server starts with.
    pub fn given(&self) -> &[(HeaderName, HeaderValue)] {
        &self.given
    }

    fn is_own(&self, url: &Url) -> bool {
        url.origin() == self.resource.origin()
    }

    /// The origin on this machine that may be asked without encryption.
    fn local(&self) -> Option<Origin> {
        let is_local = self.network().allow_private && is_loopback_http(&self.resource);
        is_local.then(|| self.resource.origin())
    }

    fn check(&self, url: &Url) -> Result<(), Failure> {
        let allowed = Allowed {
            local_http: self.local() == Some(url.origin()),
            ..Allowed::new(self.network().allow_private)
        };
        valid(url.as_str(), allowed).map(|_| ())
    }

    /// The headers a request really carries. No credential goes to another host.
    fn carried(&self, url: &Url, headers: &HeaderMap) -> HeaderMap {
        let is_own = self.is_own(url);
        let is_local = is_loopback_http(url);
        let is_given = |name: &HeaderName| self.given.iter().any(|(own, _)| own == name);
        let secrets: BTreeSet<&[u8]> = self.given.iter().map(|(_, it)| it.as_bytes()).collect();
        let drops = is_local && !self.options.local_credentials;
        let mut carried = HeaderMap::new();
        for (name, value) in headers {
            let allowed = if is_of_protocol(name.as_str()) {
                is_own
            } else {
                USUAL.contains(&name.as_str()) || is_given(name)
            };
            let leaks = !is_own && secrets.contains(value.as_bytes());
            let is_credential =
                is_given(name) || [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION].contains(name);
            if allowed && !leaks && !(drops && is_credential) {
                carried.append(name, value.clone());
            }
        }
        if is_own && !is_local {
            // A request of its own version says itself what it is part of.
            let version = header(&carried, "mcp-protocol-version");
            let is_single =
                version.as_deref() == Some(VERSION) && carried.contains_key("mcp-method");
            for (name, value) in &self.given {
                let is_fixed =
                    is_of_protocol(name.as_str()) && !name.as_str().starts_with("mcp-param-");
                if !is_single || !is_fixed {
                    carried.insert(name, value.clone());
                }
            }
        }
        carried
    }

    async fn sent(&self, mut asked: Asked) -> Result<Answer, Failure> {
        let wants_events = header(&asked.headers, ACCEPT);
        let wants_events = wants_events.is_some_and(|it| it.to_lowercase().contains(EVENTS));
        if let Some(own) = &self.own {
            return own.send(asked).await?.limited(wants_events);
        }
        self.check(&asked.url)?;
        asked.headers = self.carried(&asked.url, &asked.headers);
        let is_challenge = asked.method == Method::POST && asked.url == self.resource;
        let answer = if is_loopback_http(&asked.url) {
            self.remote.ask_here(asked).await?
        } else {
            self.remote.ask(asked, |url| self.check(url)).await?
        };
        if answer.status.is_redirection() {
            return Err(Failure::new(
                "MCP redirects are not permitted; configure the final HTTPS URL explicitly",
            ));
        }
        let answer = answer.limited(wants_events)?;
        let refuses = [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN].contains(&answer.status);
        if self.options.notes_challenges && is_challenge && refuses {
            let known = ["invalid_request", "invalid_token", "insufficient_scope"];
            let error = Challenge::of(&answer).error;
            let error = error.filter(|error| known.contains(&error.as_str()));
            let mut fields = vec![("status", answer.status.as_u16().into())];
            fields.extend(error.map(|error| ("oauthError", Value::from(error))));
            self.network().log.debug("mcp.oauth.challenge", &fields);
        }
        Ok(answer)
    }

    /// Some providers name hosts that nobody outside can reach, and give the same pages on the
    /// tool server's own.
    async fn found(&self, asked: Asked) -> Result<Answer, Failure> {
        let reads = [Method::GET, Method::HEAD].contains(&asked.method);
        if !self.options.falls_back || !reads || self.is_own(&asked.url) {
            return self.sent(asked).await;
        }
        let first = timeout(FIRST_ATTEMPT, self.sent(asked.clone())).await;
        if let Ok(Ok(answer)) = first {
            return Ok(answer);
        }
        let mut copy = asked;
        let mut url = self.resource.clone();
        url.set_path(copy.url.path());
        url.set_query(copy.url.query());
        copy.url = url;
        for name in [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION] {
            copy.headers.remove(name);
        }
        self.sent(copy).await
    }

    pub async fn send(&self, asked: Asked) -> Result<Answer, Failure> {
        if !self.options.listens {
            return self.found(asked).await;
        }
        let (url, method) = (asked.url.clone(), asked.method.clone());
        hold(&self.told).request = None;
        let mut answer = match self.found(asked).await {
            Ok(answer) => answer,
            Err(failure) => {
                let mut told = hold(&self.told);
                told.last = None;
                let is_known = told
                    .unanswered
                    .iter()
                    .any(|known| known.message == failure.message);
                if !is_known && told.unanswered.len() < MOST_FAILURES {
                    told.unanswered.push(failure.clone());
                }
                return Err(failure);
            }
        };
        if answer.is_ok() {
            let mut told = hold(&self.told);
            told.last_failed = false;
            told.last = None;
            return Ok(answer);
        }
        let refusal = rejection::read(&mut answer).await;
        let mut told = hold(&self.told);
        told.last_failed = true;
        told.request = Some(Failed {
            url,
            method,
            status: answer.status.as_u16(),
            registers_none: refusal.as_ref().is_some_and(Rejection::registers_none),
        });
        if refusal.is_some() {
            told.refusal.clone_from(&refusal);
        }
        told.last = refusal;
        drop(told);
        Ok(answer)
    }

    /// What the servers answered so far.
    pub fn told<T>(&self, read: impl FnOnce(&Told) -> T) -> T {
        read(&hold(&self.told))
    }
}
