//! Requests to addresses that people gave, each checked again wherever it is sent on to. Mirrors
//! `packages/adapters/src/mcp/{remote-mcp,mcp-redirects}.ts`.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName,
    HeaderValue, LOCATION, USER_AGENT,
};
use http::{Method, Request, StatusCode, Uri};
use rakazo_core::body::{empty, full};
use rakazo_core::egress::Proxies;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::is_blocked_port;
use rakazo_core::hosts::{address, normalize};
use rakazo_core::sites::is_public_suffix;
use rakazo_core::upstream::{HttpClient, client};
use tokio::time::timeout;
use url::Url;

use crate::address::{host_of, inspect, own_network, public_only};
use crate::answer::Answer;
use crate::failure::{SENT, Unanswered, of_type, redirect};
use crate::network::Network;

/// How long a connection may take to open.
const CONNECT: Duration = Duration::from_secs(10);
const MOST_REDIRECTS: usize = 5;
const NOT_ALLOWED: &str = "Connector redirects are not allowed";

#[derive(Clone)]
pub struct Asked {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Bytes>,
}

impl Asked {
    pub fn get(url: Url) -> Self {
        Self {
            method: Method::GET,
            url,
            headers: HeaderMap::new(),
            body: None,
        }
    }

    pub fn post(url: Url, headers: HeaderMap, body: impl Into<Bytes>) -> Self {
        Self {
            method: Method::POST,
            url,
            headers,
            body: Some(body.into()),
        }
    }
}

/// How long an answer may take to begin, and then to go on.
#[derive(Clone, Copy)]
pub struct Waits(pub Duration);

impl Default for Waits {
    fn default() -> Self {
        Self(Duration::from_secs(300))
    }
}

/// A header a person or a server gave, refused in JavaScript's words.
pub fn header_value(value: &str) -> Result<HeaderValue, Failure> {
    let mut bytes = Vec::with_capacity(value.len());
    for (index, unit) in value.encode_utf16().enumerate() {
        let byte = u8::try_from(unit).map_err(|_| {
            of_type(format!(
                "Cannot convert argument to a ByteString because the character at index {index} has a value of {unit} which is greater than 255."
            ))
        })?;
        bytes.push(byte);
    }
    let is_space = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\r' | b'\n');
    let start = bytes.iter().take_while(|byte| is_space(byte)).count();
    let end = bytes.iter().rev().take_while(|byte| is_space(byte)).count();
    let end = bytes.len().saturating_sub(end);
    let read = HeaderValue::from_bytes(bytes.get(start..end).unwrap_or_default());
    let mut read = read.map_err(|_| {
        of_type(format!(
            "Headers.append: \"{value}\" is an invalid header value."
        ))
    })?;
    read.set_sensitive(true);
    Ok(read)
}

pub fn header_name(name: &str) -> Result<HeaderName, Failure> {
    HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
        of_type(format!(
            "Headers.append: \"{name}\" is an invalid header name."
        ))
    })
}

/// Sends requests outside. Its connections close with it.
pub struct Remote {
    network: Network,
    /// Goes through the operator's proxies, to addresses that are let through.
    outside: HttpClient,
    /// Goes to this machine.
    here: HttpClient,
    waits: Waits,
}

impl Remote {
    pub fn new(network: Network, waits: Waits) -> Self {
        let check = if network.allow_private {
            own_network
        } else {
            public_only
        };
        let connector = |proxies| {
            let trust = &network.trust;
            client(trust.connector_within(proxies, Some(check), CONNECT))
        };
        Self {
            outside: connector(network.proxies.clone()),
            here: connector(Arc::new(Proxies::default())),
            network,
            waits,
        }
    }

    pub fn network(&self) -> &Network {
        &self.network
    }

    async fn once(&self, client: &HttpClient, asked: Asked) -> Result<Answer, Unanswered> {
        let Asked {
            method,
            url,
            headers,
            body,
        } = asked;
        let unsent = |detail: &str| Unanswered {
            detail: detail.into(),
            code: None,
            sent: true,
            refused: None,
        };
        if url.port().is_some_and(is_blocked_port) {
            return Err(unsent("bad port"));
        }
        let uri = url.as_str().split('#').next().unwrap_or_default();
        let uri: Uri = uri.parse().map_err(|_| unsent("Invalid URL"))?;
        let mut request = Request::new(body.map_or_else(empty, full));
        *request.method_mut() = method;
        *request.uri_mut() = uri;
        *request.headers_mut() = headers;
        let given = request.headers_mut();
        given.remove(HOST);
        for (name, value) in [
            (ACCEPT, "*/*"),
            (USER_AGENT, "undici"),
            (ACCEPT_ENCODING, "gzip, deflate"),
        ] {
            let value = HeaderValue::from_static(value);
            given.entry(name).or_insert(value);
        }
        let answer = timeout(self.waits.0, client.request(request)).await;
        let answer = answer.map_err(|_| Unanswered::too_slow())?;
        let answer = answer.map_err(|error| Unanswered::of(host_of(&url), &error))?;
        Ok(Answer::new(answer, self.waits.0))
    }

    /// Asks a server on this machine, without following where its answer points.
    pub async fn ask_here(&self, asked: Asked) -> Result<Answer, Failure> {
        let answer = self.once(&self.here, asked).await;
        answer.map_err(|unanswered| unanswered.failure())
    }

    async fn hop(&self, asked: Asked) -> Result<(Url, Answer), Failure> {
        let url = inspect(asked.url.as_str(), &self.network).await?;
        let place = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let answer = self
            .once(&self.outside, asked)
            .await
            .map_err(|unanswered| {
                if let Some(refused) = &unanswered.refused {
                    (self.network.refused)(refused);
                }
                let message = format!("Could not reach {place}: {}", unanswered.detail);
                let failure = if unanswered.sent {
                    Failure::named(SENT, message)
                } else {
                    Failure::new(message)
                };
                failure.caused_by(unanswered.failure())
            })?;
        Ok((url, answer))
    }

    /// Asks, and takes no answer that points elsewhere.
    pub async fn ask_at(&self, asked: Asked) -> Result<Answer, Failure> {
        let (_, answer) = self.hop(asked).await?;
        if answer.status.is_redirection() {
            return Err(redirect(NOT_ALLOWED));
        }
        Ok(answer)
    }

    /// Asks, and follows an answer that points elsewhere on the same site. `allows` may refuse
    /// where it points to.
    pub async fn ask(
        &self,
        mut asked: Asked,
        allows: impl Fn(&Url) -> Result<(), Failure>,
    ) -> Result<Answer, Failure> {
        let mut hops = 0;
        loop {
            let (url, answer) = self.hop(asked.clone()).await?;
            if !answer.status.is_redirection() {
                return Ok(answer);
            }
            if hops == MOST_REDIRECTS {
                return Err(redirect("Too many connector redirects"));
            }
            hops += 1;
            asked = next(&url, &answer, asked)?;
            allows(&asked.url)?;
        }
    }
}

/// The same origin, or the same name with and without `www`.
fn is_same_site(from: &Url, to: &Url) -> bool {
    if from.origin() == to.origin() {
        return true;
    }
    if to.scheme() != "https" || from.scheme() != "https" || from.port() != to.port() {
        return false;
    }
    let host = |url: &Url| {
        let host = normalize(host_of(url));
        host.strip_prefix("www.").map(str::to_owned).unwrap_or(host)
    };
    let apex = host(from);
    normalize(host_of(from)) == normalize(host_of(to))
        || (apex == host(to)
            && apex.contains('.')
            && address(&apex).is_none()
            && !is_public_suffix(&apex))
}

/// What to ask where an answer points. Neither credentials nor a sign-in go to another site.
fn next(from: &Url, answer: &Answer, asked: Asked) -> Result<Asked, Failure> {
    let status = answer.status;
    let points = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
    let location = answer
        .header(LOCATION)
        .filter(|it| points && !it.is_empty());
    let location = location.ok_or_else(|| redirect(NOT_ALLOWED))?;
    let to = from.join(&location).map_err(|_| redirect(NOT_ALLOWED))?;
    if from.scheme() == "https" && to.scheme() != "https" {
        let message = "Connector redirect from HTTPS to HTTP is not allowed";
        return Err(redirect(message));
    }
    if !is_same_site(from, &to) {
        let origin = to.origin().ascii_serialization();
        return Err(redirect(format!(
            "Connector redirect to {origin} is not allowed; configure the final HTTPS URL explicitly"
        )));
    }
    let mut asked = Asked { url: to, ..asked };
    let was_post = asked.method == Method::POST;
    if status == StatusCode::SEE_OTHER || (matches!(status.as_u16(), 301 | 302) && was_post) {
        asked.method = Method::GET;
        asked.body = None;
        asked.headers.remove(CONTENT_TYPE);
        asked.headers.remove(CONTENT_LENGTH);
    }
    Ok(asked)
}
