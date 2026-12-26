//! Finds out who signs people in to a tool server (RFC 9728) and how (RFC 8414). Mirrors the
//! discovery in `client/auth.js` of `@modelcontextprotocol/sdk`.

use http::header::{ACCEPT, HeaderName, HeaderValue};
use rakazo_core::failure::Failure;
use url::Url;

use super::endpoint::Asks;
use super::material::{Fields, list};
use super::shapes;
use crate::answer::Answer;
use crate::failure::{TYPE, wrong_address};
use crate::message::json;
use crate::remote::Asked;

const VERSION: (HeaderName, HeaderValue) = (
    HeaderName::from_static("mcp-protocol-version"),
    HeaderValue::from_static("2025-11-25"),
);
const JSON: (HeaderName, HeaderValue) = (ACCEPT, HeaderValue::from_static("application/json"));

/// Asks for a page. Browsers could be kept from it by its headers, so it is asked again without.
async fn page(
    asks: &Asks<'_>,
    url: &Url,
    headers: &[(HeaderName, HeaderValue)],
) -> Result<Option<Answer>, Failure> {
    let mut asked = Asked::get(url.clone());
    asked.headers.extend(headers.iter().cloned());
    let is_kept = |failure: &Failure| failure.is(TYPE);
    match asks.send(asked).await {
        Err(failure) if is_kept(&failure) => {}
        answer => return answer.map(Some),
    }
    match asks.send(Asked::get(url.clone())).await {
        Err(failure) if is_kept(&failure) => Ok(None),
        answer => answer.map(Some),
    }
}

fn beside(url: &Url, path: &str) -> Result<Url, Failure> {
    url.join(path).map_err(|_| wrong_address())
}

/// What the tool server says about who signs people in to it, at the address it named if any.
/// Nothing depends on why it says nothing.
pub async fn resource(asks: &Asks<'_>, server: &Url, named: Option<&Url>) -> Option<Fields> {
    const PAGE: &str = "/.well-known/oauth-protected-resource";
    let headers = [VERSION];
    let answer = if let Some(named) = named {
        page(asks, named, &headers).await.ok()?
    } else {
        let path = server.path();
        let path = path.strip_suffix('/').unwrap_or(path);
        let mut url = beside(server, &format!("{PAGE}{path}")).ok()?;
        url.set_query(server.query().filter(|query| !query.is_empty()));
        let answer = page(asks, &url, &headers).await.ok()?;
        let is_missing = |answer: &Answer| {
            !answer.is_ok() && !answer.status.is_server_error() && server.path() != "/"
        };
        if answer.as_ref().is_none_or(is_missing) {
            let url = beside(server, PAGE).ok()?;
            page(asks, &url, &headers).await.ok()?
        } else {
            answer
        }
    };
    let answer = answer.filter(Answer::is_ok)?;
    let text = answer.body.text().await.ok()?;
    shapes::resource(json(&text).ok()?).ok()
}

/// The authorization server that a tool server names first.
pub fn named(resource: &Fields) -> Option<&str> {
    let server = list(resource, "authorization_servers").next()?;
    Some(server).filter(|server| !server.is_empty())
}

/// What the authorization server says about itself.
pub async fn issuer(asks: &Asks<'_>, server: &str) -> Result<Option<Fields>, Failure> {
    const OAUTH: &str = "/.well-known/oauth-authorization-server";
    const OPENID: &str = "/.well-known/openid-configuration";
    let server = Url::parse(server).map_err(|_| wrong_address())?;
    let origin = server.origin().ascii_serialization();
    let origin = Url::parse(&origin).map_err(|_| wrong_address())?;
    let path = server.path();
    let path = path.strip_suffix('/').unwrap_or(path);
    let mut places = vec![
        (format!("{OAUTH}{path}"), false),
        (format!("{OPENID}{path}"), true),
    ];
    if server.path() != "/" {
        places.push((format!("{path}{OPENID}"), true));
    }
    for (path, is_openid) in places {
        let url = beside(&origin, &path)?;
        let Some(answer) = page(asks, &url, &[VERSION, JSON]).await? else {
            continue;
        };
        if answer.status.is_server_error() {
            let status = answer.status.as_u16();
            let kind = if is_openid {
                "OpenID provider"
            } else {
                "OAuth"
            };
            let message = format!("HTTP {status} trying to load {kind} metadata from {url}");
            return Err(Failure::new(message));
        }
        if !answer.is_ok() {
            continue;
        }
        let metadata = json(&answer.body.text().await?)?;
        let read = if is_openid {
            shapes::openid
        } else {
            shapes::issuer
        };
        return read(metadata).map(Some);
    }
    Ok(None)
}
