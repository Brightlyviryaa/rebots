//! The requests of one sign-in, begun or ended by a person, and what went wrong with it in words
//! for them. Mirrors `packages/adapters/src/mcp/oauth/{mcp-oauth-network,mcp-oauth-dcr}.ts`.

use std::sync::Arc;
use std::time::Duration;

use http::Method;
use rakazo_core::failure::Failure;
use tokio::time::timeout;
use url::Url;

use super::default_clients::Clients;
use super::endpoint::{Asks, Endpoint, INVALID_GRANT, error, error_code};
use super::flow::{Ask, Outcome, Wanted, sign_in as run};
use super::issuers::known;
use super::material::{Fields, Material, list, object, text};
use super::sign_in::{PROOFS, SignIn, client_of, resource_of};
use super::{REFUSED, STORE, UNAVAILABLE, discovery, secrets};
use crate::failure::{UNAUTHORIZED, is_unreachable, said, sanitize, wrong_address};
use crate::fetcher::{Fetcher, Options};
use crate::network::Network;
use crate::session::Session;

const HANDSHAKE: Duration = Duration::from_secs(15);
const INSPECTION: Duration = Duration::from_secs(5);
/// How long a server may take to renew a grant.
const RENEWAL: Duration = Duration::from_secs(15);

pub struct Exchange {
    fetcher: Arc<Fetcher>,
    /// What no message may show.
    secrets: Vec<String>,
}

fn fetcher(
    endpoint: &Url,
    material: &Material,
    network: Network,
    falls_back: bool,
) -> Result<Fetcher, Failure> {
    let options = Options {
        local_credentials: true,
        falls_back,
        listens: true,
        ..Options::default()
    };
    let headers = secrets::headers(material);
    Fetcher::new(endpoint.clone(), &headers, network, options)
}

/// The scope that was set with the client, which goes before any that a server wants.
fn asks_for(sign_in: &SignIn) -> Ask {
    Ask {
        scope: sign_in.scope().filter(|scope| !scope.is_empty()),
        metadata: None,
    }
}

impl Exchange {
    /// The requests may carry the headers and the key in `material`. Where only the
    /// authorization server's own word counts, nothing `falls_back` to the tool server's.
    pub fn new<'a>(
        endpoint: &Url,
        material: &Material,
        more_secrets: impl IntoIterator<Item = &'a str>,
        network: Network,
        falls_back: bool,
    ) -> Result<Self, Failure> {
        let fetcher = fetcher(endpoint, material, network, falls_back)?;
        let mut secrets = secrets::of(material);
        secrets.extend(more_secrets.into_iter().map(str::to_owned));
        Ok(Self {
            fetcher: Arc::new(fetcher),
            secrets,
        })
    }

    fn asks(&self) -> Asks<'_> {
        Asks {
            fetcher: &self.fetcher,
            with_given: false,
        }
    }

    /// Greets the tool server, which has the person sign in if it wants that. Some ask for it
    /// only when a tool is used, so one that just says who signs people in counts as well.
    pub async fn begin(&self, sign_in: &Arc<SignIn>) -> Result<(), Failure> {
        let _session = Session::greet(self.fetcher.clone(), sign_in.clone(), HANDSHAKE).await?;
        if sign_in.leads_to().is_some() || sign_in.tokens().await.is_some() {
            return Ok(());
        }
        let server = self.fetcher.resource();
        let Some(resource) = discovery::resource(&self.asks(), server, None).await else {
            return Ok(());
        };
        let Some(named) = discovery::named(&resource).map(str::to_owned) else {
            return Ok(());
        };
        // Found again it might not be there, and the tool server would count as its own.
        let found = [
            ("authorizationServerUrl", named.into()),
            ("resourceMetadata", resource.into()),
        ];
        let found = found.map(|(name, value)| (name.to_owned(), value));
        sign_in.save_discovery(Fields::from_iter(found)).await?;
        let wanted = Wanted {
            server,
            ask: &asks_for(sign_in),
            code: None,
        };
        run(sign_in, &self.asks(), &wanted).await?;
        Ok(())
    }

    /// Ends a sign-in to the tool server with the code that the person came back with.
    pub async fn finish(&self, sign_in: &SignIn, code: &str) -> Result<(), Failure> {
        let wanted = Wanted {
            server: self.fetcher.resource(),
            ask: &Ask::default(),
            code: Some(code),
        };
        match run(sign_in, &self.asks(), &wanted).await? {
            Outcome::SignedIn => Ok(()),
            Outcome::Sent => Err(Failure::named(UNAUTHORIZED, "Failed to authorize")),
        }
    }

    /// Begins or ends a sign-in where no tool server says who signs people in: one that is a
    /// command has no address, and its client names the authorization server.
    pub async fn at_issuer(
        &self,
        sign_in: &SignIn,
        server: &str,
        code: Option<&str>,
    ) -> Result<(), Failure> {
        if code.is_none() {
            let found = [("authorizationServerUrl".to_owned(), server.into())];
            sign_in.save_discovery(Fields::from_iter(found)).await?;
        }
        let wanted = Wanted {
            server: &Url::parse(server).map_err(|_| wrong_address())?,
            ask: &asks_for(sign_in),
            code,
        };
        run(sign_in, &self.asks(), &wanted).await?;
        Ok(())
    }

    /// Whether the last answer refused the address that people come back to.
    pub fn refused_redirect(&self) -> bool {
        self.fetcher.told(|told| {
            let last = told.last.as_ref();
            last.is_some_and(|last| last.code == "invalid_redirect_uri")
        })
    }

    /// Whether the last answer refused to register a client: this server only takes those that
    /// people register themselves.
    pub fn refused_registration(&self, sign_in: &SignIn) -> bool {
        let found = sign_in.discovery();
        let found = found.as_ref();
        let metadata = found.and_then(|found| object(found, "authorizationServerMetadata"));
        let page = metadata.and_then(|metadata| text(metadata, "registration_endpoint"));
        let Some(page) = page.and_then(|page| Url::parse(page).ok()) else {
            return false;
        };
        self.fetcher.told(|told| {
            told.request.as_ref().is_some_and(|failed| {
                let refuses = matches!(failed.status, 401 | 403)
                    || (failed.status == 400 && failed.registers_none);
                failed.method == Method::POST && refuses && failed.url == page
            })
        })
    }

    /// A failure in words for the person, with what the servers said but nothing secret.
    pub fn explained(&self, sign_in: &SignIn, failure: Failure, message: &str) -> Failure {
        if failure.is(STORE) {
            return failure;
        }
        // Some may only have come with this sign-in.
        let mut hidden = secrets::of(&sign_in.material());
        hidden.extend_from_slice(&self.secrets);
        let reason = sanitize(&said(&failure), &hidden);
        let is_same =
            |known: &Failure| known.kind == failure.kind && known.message == failure.message;
        let (is_ours, has_failed, surfaced) = self.fetcher.told(|told| {
            let refusal = told.refusal.as_ref();
            (
                told.unanswered.iter().any(is_same),
                told.last_failed,
                refusal.and_then(|refusal| refusal.explains(&reason, &hidden)),
            )
        });
        if is_ours {
            let kind = if is_unreachable(&failure) {
                UNAVAILABLE
            } else {
                REFUSED
            };
            return Failure::named(kind, reason).caused_by(failure);
        }
        let detail = surfaced.as_deref().unwrap_or(&reason);
        let log = &self.fetcher.network().log;
        log.warn(&format!("{message}: {detail}"), &[]);
        // After a good answer only a server's own word is a refusal, and all else our fault.
        if !has_failed && error_code(&failure).is_none() && !failure.is(REFUSED) {
            return Failure::new(format!("{message}: {reason}"));
        }
        let message = match surfaced {
            Some(detail) => format!("{message}: {detail}"),
            None => message.to_owned(),
        };
        Failure::named(REFUSED, message).caused_by(failure)
    }
}

/// Spends a refresh token at the authorization server that was found for the sign-in.
/// `has_all_defaults` tells that a default client which is missing was removed, not misread.
pub async fn renewed(
    material: &Material,
    refresh_token: &str,
    endpoint: Option<&str>,
    (defaults, has_all_defaults): (&Clients, bool),
    network: Network,
) -> Result<Fields, Failure> {
    let cannot = || Failure::new("MCP OAuth state cannot refresh");
    let client = client_of(material, defaults, endpoint)?;
    let server = material.issuer().ok_or_else(cannot)?;
    let Some(client) = client else {
        // Such a grant can never be renewed, so the person signs in again.
        return Err(if has_all_defaults {
            error(INVALID_GRANT, "The OAuth client was removed")
        } else {
            cannot()
        });
    };
    let bound = material.client();
    let bound = bound.and_then(|client| text(client, "authorization_server"));
    let target = Url::parse(endpoint.or(bound).unwrap_or(server)).map_err(|_| wrong_address())?;
    let allows_private = network.allow_private;
    let fetcher = fetcher(&target, &Material::default(), network, true)?;
    let found = material.discovery();
    let part = |name: &str| found.and_then(|found| object(found, name));
    let resource = part("resourceMetadata").and_then(|resource| text(resource, "resource"));
    let resource = resource_of(resource, allows_private);
    let asked = Endpoint {
        server,
        metadata: part("authorizationServerMetadata"),
        client: &client,
        resource: resource.as_ref(),
    };
    let asks = Asks {
        fetcher: &fetcher,
        with_given: false,
    };
    let late = |_| {
        let message = "The operation was aborted due to timeout";
        Failure::named(rakazo_core::fetch::LATE, message)
    };
    let tokens = timeout(RENEWAL, asked.renewed(&asks, refresh_token)).await;
    tokens.map_err(late)?
}

/// What signing in to a server takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// People have to register a client themselves.
    pub client: bool,
    pub server: Option<String>,
}

/// Finds out whether people have to register a client before they can sign in to a server. One
/// that does not say so in time needs nothing.
pub async fn needs(endpoint: &str, defaults: &Clients, network: Network) -> Needs {
    let work = async {
        let server = Url::parse(endpoint).ok()?;
        let falls_back = !defaults.lists(Some(endpoint));
        let fetcher = fetcher(&server, &Material::default(), network, falls_back).ok()?;
        let asks = Asks {
            fetcher: &fetcher,
            with_given: false,
        };
        let resource = discovery::resource(&asks, &server, None).await?;
        let named = discovery::named(&resource).filter(|named| Url::parse(named).is_ok())?;
        let metadata = discovery::issuer(&asks, named).await.ok()?;
        let client = metadata.is_some_and(|metadata| {
            let accepted: Vec<&str> =
                list(&metadata, "token_endpoint_auth_methods_supported").collect();
            let can_prove = accepted.is_empty() || PROOFS.iter().any(|it| accepted.contains(it));
            let registers = text(&metadata, "registration_endpoint").is_some();
            let mut material = Material::default();
            let found = [
                ("authorizationServerUrl", named.into()),
                ("authorizationServerMetadata", metadata.into()),
            ];
            let found = Fields::from_iter(found.map(|(name, value)| (name.to_owned(), value)));
            let oauth = material.oauth.get_or_insert_default();
            oauth.insert("discoveryState".into(), found.into());
            let has_default = defaults.apply(&material, Some(endpoint));
            !has_default && (!registers || !can_prove || known(Some(named)).restricted)
        });
        Some(Needs {
            client,
            server: Some(named.to_owned()),
        })
    };
    let needs = timeout(INSPECTION, work).await;
    needs.ok().flatten().unwrap_or_default()
}

/// Drops a client that the server registered for another address to come back to. Nothing of
/// that is kept before a new one took its place, which the answer tells.
pub fn drop_other_client(material: &mut Material, redirect: &str) -> bool {
    let is_own = |client: &Fields| {
        let mut registered = list(client, "redirect_uris").peekable();
        if registered.peek().is_some() {
            return registered.any(|own| own == redirect);
        }
        let oauth = material.oauth.as_ref();
        let last = oauth.and_then(|oauth| text(oauth, "redirectUri"));
        last.is_none_or(|last| last == redirect)
    };
    if material.client().is_some() || material.registered().is_none_or(is_own) {
        return false;
    }
    if let Some(oauth) = &mut material.oauth {
        oauth.shift_remove("clientInformation");
        oauth.shift_remove("codeVerifier");
    }
    true
}

/// Whether what a sign-in ends with must wait for its tokens, as something else is kept: other
/// tokens, or another client.
pub fn waits_for_grant(stored: &Material, own: Option<&Fields>) -> bool {
    stored.tokens().is_some()
        || stored
            .registered()
            .is_some_and(|client| Some(client) != own)
}
