//! Requests to an authorization server: for a client and for tokens. Mirrors
//! `client/auth.js` of `@modelcontextprotocol/sdk`.

use base64::Engine;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::Value;
use url::Url;
use url::form_urlencoded::Serializer;

use super::material::{Fields, list, text};
use super::{NO_REGISTRATION, shapes};
use crate::answer::Answer;
use crate::failure::{name, wrong_address};
use crate::fetcher::Fetcher;
use crate::message::json;
use crate::remote::{Asked, header_value};

pub const INVALID_CLIENT: &str = "InvalidClientError";
pub const INVALID_GRANT: &str = "InvalidGrantError";
pub const UNAUTHORIZED_CLIENT: &str = "UnauthorizedClientError";
pub const SERVER_ERROR: &str = "ServerError";
pub const BUSY: &str = "TemporarilyUnavailableError";

/// OAuth's own errors by their code. Any other counts as the server's.
const ERRORS: [(&str, &str); 17] = [
    ("invalid_request", "InvalidRequestError"),
    ("invalid_client", INVALID_CLIENT),
    ("invalid_grant", INVALID_GRANT),
    ("unauthorized_client", UNAUTHORIZED_CLIENT),
    ("unsupported_grant_type", "UnsupportedGrantTypeError"),
    ("invalid_scope", "InvalidScopeError"),
    ("access_denied", "AccessDeniedError"),
    ("server_error", SERVER_ERROR),
    ("temporarily_unavailable", BUSY),
    ("unsupported_response_type", "UnsupportedResponseTypeError"),
    ("unsupported_token_type", "UnsupportedTokenTypeError"),
    ("invalid_token", "InvalidTokenError"),
    ("method_not_allowed", "MethodNotAllowedError"),
    ("too_many_requests", "TooManyRequestsError"),
    ("invalid_client_metadata", "InvalidClientMetadataError"),
    ("insufficient_scope", "InsufficientScopeError"),
    ("invalid_target", "InvalidTargetError"),
];

/// The code of an error of OAuth's own.
pub fn error_code(failure: &Failure) -> Option<&'static str> {
    let mut errors = ERRORS.into_iter();
    let (code, _) = errors.find(|(_, name)| failure.is(name))?;
    Some(code)
}

pub fn error(name: &'static str, message: impl Into<String>) -> Failure {
    Failure::named(name, message)
}

/// How the servers of one sign-in are asked.
#[derive(Clone, Copy)]
pub struct Asks<'a> {
    pub fetcher: &'a Fetcher,
    /// Whether the person's own headers for the tool server are offered as well. They still go to
    /// nobody but that server.
    pub with_given: bool,
}

impl Asks<'_> {
    pub async fn send(&self, mut asked: Asked) -> Result<Answer, Failure> {
        for (name, value) in self.fetcher.given() {
            if self.with_given && !asked.headers.contains_key(name) {
                asked.headers.insert(name, value.clone());
            }
        }
        self.fetcher.send(asked).await
    }
}

/// What a server says when it refuses.
async fn refusal(answer: Answer) -> Failure {
    let status = answer.status.as_u16();
    let body = match answer.body.text().await {
        Ok(body) => body,
        Err(failure) => return failure,
    };
    let read = |body: &str| {
        let body = json(body)?;
        let wrong = || crate::message::invalid("refusal", "expected an OAuth error");
        let Value::Object(body) = body else {
            return Err(wrong());
        };
        let text = |name: &str| match body.get(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(wrong()),
        };
        let code = text("error")?.ok_or_else(wrong)?;
        text("error_uri")?;
        let mut errors = ERRORS.into_iter();
        let known = errors.find(|(own, _)| *own == code);
        let known = known.map_or(SERVER_ERROR, |(_, name)| name);
        Ok(error(known, text("error_description")?.unwrap_or_default()))
    };
    read(&body).unwrap_or_else(|wrong| {
        let kind = name(&wrong);
        let message = format!(
            "HTTP {status}: Invalid OAuth error response: {kind}: {wrong}. Raw body: {body}"
        );
        error(SERVER_ERROR, message)
    })
}

/// How a client proves itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Proof {
    Header,
    Body,
    Nothing,
}

fn proof(client: &Fields, accepted: &[&str]) -> Proof {
    let all = [
        ("client_secret_basic", Proof::Header),
        ("client_secret_post", Proof::Body),
        ("none", Proof::Nothing),
    ];
    let accepts = |name: &str| accepted.contains(&name);
    let own = text(client, "token_endpoint_auth_method");
    let own = own.and_then(|own| all.into_iter().find(|(name, _)| *name == own));
    if let Some((name, proof)) = own
        && (accepted.is_empty() || accepts(name))
    {
        return proof;
    }
    let has_secret = client.contains_key("client_secret");
    if accepted.is_empty() {
        return if has_secret {
            Proof::Header
        } else {
            Proof::Nothing
        };
    }
    let first = all
        .into_iter()
        .find(|(name, proof)| accepts(name) && (has_secret || *proof == Proof::Nothing));
    match first {
        Some((_, proof)) => proof,
        None if has_secret => Proof::Body,
        None => Proof::Nothing,
    }
}

fn address(
    metadata: Option<&Fields>,
    name: &str,
    server: &str,
    path: &str,
) -> Result<Url, Failure> {
    let url = match metadata.and_then(|metadata| text(metadata, name)) {
        Some(url) => Url::parse(url),
        None => Url::parse(server).and_then(|server| server.join(path)),
    };
    url.map_err(|_| wrong_address())
}

/// An authorization server and the client that asks it.
#[derive(Clone, Copy)]
pub struct Endpoint<'a> {
    pub server: &'a str,
    pub metadata: Option<&'a Fields>,
    pub client: &'a Fields,
    /// What the tokens are for.
    pub resource: Option<&'a Url>,
}

impl Endpoint<'_> {
    pub fn asked(&self, form: &[(&str, &str)]) -> Result<Asked, Failure> {
        let url = address(self.metadata, "token_endpoint", self.server, "/token")?;
        let mut headers = HeaderMap::new();
        let kind = "application/x-www-form-urlencoded";
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        let mut form = form.to_vec();
        form.extend(self.resource.map(|url| ("resource", url.as_str())));
        let id = self.client.get("client_id").and_then(Value::as_str);
        let id = id.unwrap_or_default();
        let secret = text(self.client, "client_secret");
        let accepted = self.metadata.into_iter();
        let accepted =
            accepted.flat_map(|metadata| list(metadata, "token_endpoint_auth_methods_supported"));
        match proof(self.client, &accepted.collect::<Vec<_>>()) {
            Proof::Header => {
                let secret = secret.ok_or_else(|| {
                    Failure::new("client_secret_basic authentication requires a client_secret")
                })?;
                let pair = format!("{id}:{secret}");
                let pair = pair.chars().map(|letter| u8::try_from(letter).ok());
                let pair = pair
                    .collect::<Option<Vec<u8>>>()
                    .ok_or_else(|| Failure::named("InvalidCharacterError", "Invalid character"))?;
                let pair = js::BASE64.encode(pair);
                headers.insert(AUTHORIZATION, header_value(&format!("Basic {pair}"))?);
            }
            Proof::Body => {
                form.push(("client_id", id));
                form.extend(secret.map(|secret| ("client_secret", secret)));
            }
            Proof::Nothing => form.push(("client_id", id)),
        }
        let mut body = Serializer::new(String::new());
        body.extend_pairs(form);
        Ok(Asked::post(url, headers, body.finish()))
    }

    pub async fn tokens(&self, asks: &Asks<'_>, form: &[(&str, &str)]) -> Result<Fields, Failure> {
        let answer = asks.send(self.asked(form)?).await?;
        if !answer.is_ok() {
            return Err(refusal(answer).await);
        }
        shapes::tokens(json(&answer.body.text().await?)?)
    }

    /// Asks for new tokens. A server that returns no new refresh token means the old one to stay.
    pub async fn renewed(&self, asks: &Asks<'_>, refresh_token: &str) -> Result<Fields, Failure> {
        let tokens = self.tokens(asks, &renewal(refresh_token)).await?;
        Ok(with_token(refresh_token, tokens))
    }
}

pub fn renewal(refresh_token: &str) -> [(&str, &str); 2] {
    [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ]
}

pub fn with_token(refresh_token: &str, mut tokens: Fields) -> Fields {
    let token = tokens.entry("refresh_token");
    token.or_insert_with(|| refresh_token.into());
    tokens
}

/// Registers a client (RFC 7591).
pub async fn register(
    asks: &Asks<'_>,
    server: &str,
    metadata: Option<&Fields>,
    mut client: Fields,
    scope: Option<&str>,
) -> Result<Fields, Failure> {
    if metadata.is_some_and(|metadata| text(metadata, "registration_endpoint").is_none()) {
        return Err(Failure::new(NO_REGISTRATION));
    }
    let url = address(metadata, "registration_endpoint", server, "/register")?;
    client.extend(scope.map(|scope| ("scope".to_owned(), scope.into())));
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let answer = asks.send(Asked::post(url, headers, js::json_text(&client)));
    let answer = answer.await?;
    if !answer.is_ok() {
        return Err(refusal(answer).await);
    }
    shapes::client(json(&answer.body.text().await?)?)
}
