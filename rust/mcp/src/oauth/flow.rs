//! One round of signing in: finds the authorization server, registers a client where there is
//! none, and gets tokens or sends the person there. Mirrors `auth` in `client/auth.js` of
//! `@modelcontextprotocol/sdk`.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::prelude::*;
use rakazo_core::failure::Failure;
use rakazo_core::random;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::discovery;
use super::endpoint::{
    Asks, Endpoint, INVALID_CLIENT, INVALID_GRANT, SERVER_ERROR, UNAUTHORIZED_CLIENT, error_code,
    register, renewal, with_token,
};
use super::material::{Fields, is_given, list, object, text};
use super::shapes;
use super::sign_in::{Ended, SignIn, resource_of, set_param};
use crate::failure::wrong_address;

/// What a server asked for as it refused: where it says who signs people in, and which rights
/// it wants.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub metadata: Option<Url>,
    pub scope: Option<String>,
}

/// Where to sign in, and with what.
#[derive(Clone, Copy)]
pub struct Wanted<'a> {
    pub server: &'a Url,
    pub ask: &'a Ask,
    /// What the person came back with.
    pub code: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    SignedIn,
    /// The person has to go to the authorization server.
    Sent,
}

/// Whether two addresses of authorization servers are the same, but for a slash at the end.
fn is_same_server(one: &str, other: &str) -> bool {
    let read = |one: &str| Url::parse(one).map(String::from);
    let (one, other) = match (read(one), read(other)) {
        (Ok(one), Ok(other)) => (one, other),
        _ => (one.to_owned(), other.to_owned()),
    };
    one == other || one.strip_suffix('/') == Some(&other) || other.strip_suffix('/') == Some(&one)
}

/// What is kept for this authorization server. What another one gave never goes to it.
fn of_server(kept: Option<Fields>, server: &str) -> Option<Fields> {
    let mut kept = kept?;
    match kept.get("issuer") {
        Some(Value::String(own)) if !is_same_server(own, server) => return None,
        Some(Value::String(_)) | None => {}
        Some(_) => {
            kept.shift_remove("issuer");
        }
    }
    Some(kept)
}

fn marked(mut fields: Fields, server: &str) -> Fields {
    fields.insert("issuer".into(), server.into());
    fields
}

fn elsewhere(client: &Fields, server: &str) -> Failure {
    let own = text(client, "issuer").unwrap_or_default();
    Failure::new(format!(
        "OAuth client information is bound to authorization server {own} and is not presented to {server}. Clear the stored client information, or correct `expectedIssuer`, if the authorization server has moved."
    ))
}

/// Who signs people in, as found or as kept.
struct Found {
    server: String,
    metadata: Option<Fields>,
    resource: Option<Fields>,
}

/// Finds out who signs people in to a server. One that does not say does so itself.
async fn found(asks: &Asks<'_>, server: &Url, page: Option<&Url>) -> Result<Found, Failure> {
    let resource = discovery::resource(asks, server, page).await;
    let named = resource.as_ref().and_then(discovery::named);
    let issuer = match named {
        Some(named) => named.to_owned(),
        None => server.join("/").map_err(|_| wrong_address())?.into(),
    };
    Ok(Found {
        metadata: discovery::issuer(asks, &issuer).await?,
        server: issuer,
        resource,
    })
}

/// Reads what is kept, completes it, and keeps what was added.
async fn discovered(
    sign_in: &SignIn,
    asks: &Asks<'_>,
    wanted: &Wanted<'_>,
) -> Result<Found, Failure> {
    let kept = sign_in.discovery().unwrap_or_default();
    let page = match &wanted.ask.metadata {
        Some(page) => Some(page.clone()),
        None => {
            let page = text(&kept, "resourceMetadataUrl").map(Url::parse);
            page.transpose().map_err(|_| wrong_address())?
        }
    };
    let found = match text(&kept, "authorizationServerUrl") {
        None => found(asks, wanted.server, page.as_ref()).await?,
        Some(server) => {
            let metadata = object(&kept, "authorizationServerMetadata").cloned();
            let resource = object(&kept, "resourceMetadata").cloned();
            let had = (metadata.is_some(), resource.is_some());
            let metadata = match metadata {
                Some(metadata) => Some(metadata),
                None => discovery::issuer(asks, server).await?,
            };
            let resource = match resource {
                Some(resource) => Some(resource),
                None => discovery::resource(asks, wanted.server, page.as_ref()).await,
            };
            let found = Found {
                server: server.to_owned(),
                metadata,
                resource,
            };
            if had == (found.metadata.is_some(), found.resource.is_some()) {
                return Ok(found);
            }
            found
        }
    };
    let fields = [
        ("authorizationServerUrl", Some(found.server.clone().into())),
        (
            "resourceMetadataUrl",
            page.map(|page| Value::from(page.as_str())),
        ),
        (
            "resourceMetadata",
            found.resource.clone().map(Value::Object),
        ),
        (
            "authorizationServerMetadata",
            found.metadata.clone().map(Value::Object),
        ),
    ];
    let fields = fields.into_iter();
    let fields = fields.filter_map(|(name, value)| Some((name.to_owned(), value?)));
    sign_in.save_discovery(fields.collect()).await?;
    Ok(found)
}

/// A secret that only whoever began the sign-in knows, and what the server gets of it.
fn proof() -> Result<(String, String), Failure> {
    let verifier = URL_SAFE_NO_PAD.encode(random::bytes::<32>()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    Ok((verifier, challenge))
}

/// Where a person goes to sign in, and the secret that ends it.
fn way(
    sign_in: &SignIn,
    endpoint: &Endpoint<'_>,
    scope: Option<&str>,
) -> Result<(Url, String), Failure> {
    let url = match endpoint.metadata {
        Some(metadata) => {
            let url = text(metadata, "authorization_endpoint").unwrap_or_default();
            let url = Url::parse(url).map_err(|_| wrong_address())?;
            let accepts = |name: &str, one: &str| list(metadata, name).any(|own| own == one);
            if !accepts("response_types_supported", "code") {
                return Err(Failure::new(
                    "Incompatible auth server: does not support response type code",
                ));
            }
            let challenges = "code_challenge_methods_supported";
            if is_given(metadata.get(challenges)) && !accepts(challenges, "S256") {
                return Err(Failure::new(
                    "Incompatible auth server: does not support code challenge method S256",
                ));
            }
            url
        }
        None => {
            let server = Url::parse(endpoint.server);
            let url = server.and_then(|server| server.join("/authorize"));
            url.map_err(|_| wrong_address())?
        }
    };
    let (verifier, challenge) = proof()?;
    let redirect = sign_in.redirect().unwrap_or_default();
    let scope = scope.filter(|scope| !scope.is_empty());
    let id = text(endpoint.client, "client_id").unwrap_or_default();
    let mut url = url;
    for (name, value) in [
        ("response_type", Some("code")),
        ("client_id", Some(id)),
        ("code_challenge", Some(&challenge)),
        ("code_challenge_method", Some("S256")),
        ("redirect_uri", Some(&redirect)),
        ("state", sign_in.state()),
        ("scope", scope),
    ] {
        if let Some(value) = value {
            set_param(&mut url, name, value);
        }
    }
    if scope.is_some_and(|scope| scope.contains("offline_access")) {
        url.query_pairs_mut().append_pair("prompt", "consent");
    }
    if let Some(resource) = endpoint.resource {
        set_param(&mut url, "resource", resource.as_str());
    }
    Ok((url, verifier))
}

async fn once(sign_in: &SignIn, asks: &Asks<'_>, wanted: &Wanted<'_>) -> Result<Outcome, Failure> {
    let found = discovered(sign_in, asks, wanted).await?;
    let Found {
        server,
        metadata,
        resource,
    } = &found;
    let metadata = metadata.as_ref();
    let about = resource.as_ref();
    let resource = about.and_then(|resource| text(resource, "resource"));
    let resource = resource_of(resource, sign_in.allows_private());
    let asked = wanted.ask.scope.clone().filter(|scope| !scope.is_empty());
    let scope = asked.or_else(|| {
        let scopes: Vec<&str> = list(about?, "scopes_supported").collect();
        Some(scopes.join(" ")).filter(|scopes| !scopes.is_empty())
    });
    let scope = match scope {
        Some(scope) => Some(scope),
        None => text(&sign_in.about_us()?, "scope").map(str::to_owned),
    };
    let kept = sign_in.client()?;
    let client = of_server(kept.clone(), server);
    if let (Some(kept), None, None) = (&kept, &client, sign_in.redirect()) {
        return Err(elsewhere(kept, server));
    }
    // One that no server is known to have given belongs to the first that accepts it.
    let accepted = client
        .clone()
        .filter(|client| !client.contains_key("issuer"));
    let accepted = async || {
        if let Some(client) = accepted.clone() {
            // Nothing was lost when this fails: it only stays as it was.
            let _ = sign_in.save_client(marked(client, server)).await;
        }
    };
    let client = match client {
        Some(client) => client,
        None if wanted.code.is_some() => {
            return Err(Failure::new(
                "Existing OAuth client information is required when exchanging an authorization code",
            ));
        }
        None => {
            let about_us = sign_in.about_us()?;
            let client = register(asks, server, metadata, about_us, scope.as_deref()).await?;
            let client = marked(client, server);
            sign_in.save_client(client.clone()).await?;
            client
        }
    };
    if wanted.code.is_some() || sign_in.redirect().is_none() {
        let kept = sign_in.client()?.unwrap_or_default();
        let client = of_server(Some(kept.clone()), server);
        let client = client.ok_or_else(|| elsewhere(&kept, server))?;
        sign_in.about_us()?;
        let code = wanted.code.filter(|code| !code.is_empty()).ok_or_else(|| {
            Failure::new("Either provider.prepareTokenRequest() or authorizationCode is required")
        })?;
        let redirect = sign_in.redirect().unwrap_or_default();
        let endpoint = Endpoint {
            server,
            metadata,
            client: &client,
            resource: resource.as_ref(),
        };
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", &sign_in.verifier()?),
            ("redirect_uri", &redirect),
        ];
        let tokens = endpoint.tokens(asks, &form).await?;
        accepted().await;
        sign_in.save_tokens(marked(tokens, server)).await?;
        return Ok(Outcome::SignedIn);
    }
    let endpoint = Endpoint {
        server,
        metadata,
        client: &client,
        resource: resource.as_ref(),
    };
    let tokens = of_server(sign_in.tokens().await, server);
    let token = tokens.as_ref().and_then(|it| text(it, "refresh_token"));
    if let Some(token) = token {
        let renewed = async {
            let tokens = if sign_in.renews() {
                // What cannot be asked is not asked there either.
                endpoint.asked(&renewal(token))?;
                let tokens = sign_in.renewed(token).await?;
                with_token(token, shapes::tokens(Value::Object(tokens))?)
            } else {
                endpoint.renewed(asks, token).await?
            };
            accepted().await;
            sign_in.save_tokens(marked(tokens, server)).await
        };
        match renewed.await {
            Ok(()) => return Ok(Outcome::SignedIn),
            Err(failure) => {
                let code = error_code(&failure);
                if code.is_some() && !failure.is(SERVER_ERROR) {
                    return Err(failure);
                }
            }
        }
    }
    let (url, verifier) = way(sign_in, &endpoint, scope.as_deref())?;
    sign_in.save_verifier(&verifier).await?;
    sign_in.send_to(&url).await?;
    Ok(Outcome::Sent)
}

/// Signs in. What the server no longer knows is given up, and then it is tried once more.
pub async fn sign_in(
    sign_in: &SignIn,
    asks: &Asks<'_>,
    wanted: &Wanted<'_>,
) -> Result<Outcome, Failure> {
    let failure = match once(sign_in, asks, wanted).await {
        Ok(outcome) => return Ok(outcome),
        Err(failure) => failure,
    };
    let ended = if failure.is(INVALID_CLIENT) || failure.is(UNAUTHORIZED_CLIENT) {
        Ended::All
    } else if failure.is(INVALID_GRANT) {
        Ended::Tokens
    } else {
        return Err(failure);
    };
    sign_in.give_up(ended).await?;
    once(sign_in, asks, wanted).await
}
