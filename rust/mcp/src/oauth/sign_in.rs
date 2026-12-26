//! One sign-in to a tool server: what it holds, and how that is kept. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-provider.ts`.

use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::future::{FutureExt, Shared};
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::js;
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use rakazo_core::secrets::Secret;
use serde_json::{Value, json};
use tokio::sync::Mutex as Queue;
use url::Url;

use super::default_clients::{Client, Clients, params};
use super::endpoint::{BUSY, INVALID_GRANT, error, error_code};
use super::issuers::known;
use super::material::{
    Fields, Grant, GrantKey, Material, is_given, is_over, is_same_client, list, now, object, text,
};
use super::{NO_REGISTRATION, REFUSED, STORE, mismatch, reauthorize, refused, refuses_credential};
use crate::address::{Allowed, host_of, valid};
use crate::failure::{name, wrong_address};

/// The longest address that people are sent to.
const LONGEST: usize = 8_192;
/// The scope that asks for a refresh token.
const OFFLINE: &str = "offline_access";
/// How a client that a server registers for us can prove itself, best first: by the sign-in
/// itself, or with a secret in the body or in a header.
pub const PROOFS: [&str; 3] = ["none", "client_secret_post", "client_secret_basic"];

pub type Work<T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send>>;

/// Where what a sign-in holds is kept. Work that began has to end even when nobody waits for it
/// any longer: tokens that were issued and not kept are lost.
pub trait Store: Send + Sync {
    /// Keeps it. `seen` is the grant that was kept when the sign-in last looked: another one by
    /// now stays, and is the answer. Without it, the sign-in's grant replaces any.
    fn keep(&self, material: Material, seen: Option<GrantKey>) -> Work<Option<Grant>>;

    /// Whether it knows who renews a grant.
    fn renews(&self) -> bool;

    /// Renews the grant with this refresh token, and answers what is kept then.
    fn renew(&self, refresh_token: String) -> Work<Grant>;
}

/// What is not kept yet.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Defer {
    #[default]
    Nothing,
    /// All but newly issued tokens.
    BeforeGrant,
    All,
}

/// How to sign in.
#[derive(Clone, Default)]
pub struct Settings {
    /// Where people come back to.
    pub redirect: Option<String>,
    pub state: Option<String>,
    /// Whether a person is there to go to the authorization server.
    pub asks_person: bool,
    /// Whether the person may pick another account than the one in use there.
    pub another_account: bool,
    pub allow_private: bool,
    pub defaults: Arc<Clients>,
    /// The tool server's address, which decides whether a default client may be used.
    pub endpoint: Option<String>,
    pub defer: Defer,
}

#[derive(Clone)]
struct Renewal {
    id: u64,
    oauth: u64,
    tokens: Option<u64>,
    work: Shared<Work<Grant>>,
}

struct Held {
    material: Material,
    /// Tell whether the tokens, or all of the sign-in, were replaced meanwhile.
    tokens: Option<u64>,
    oauth: u64,
    last: u64,
    /// The grant that was kept when this was last read or written.
    seen: GrantKey,
    defer: Defer,
    /// Tokens that were given to a flow in place of a server's answer.
    served: Option<(u64, Fields)>,
    renewal: Option<Renewal>,
    /// Where the person goes next.
    leads_to: Option<Url>,
}

impl Held {
    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn put(&mut self, grant: Grant) {
        self.tokens = grant.tokens.is_some().then(|| self.next());
        if let Some(oauth) = &mut self.material.oauth {
            grant.apply(oauth);
        }
    }

    fn oauth(&mut self) -> &mut Fields {
        self.material.oauth.get_or_insert_default()
    }

    fn set(&mut self, name: &str, value: impl Into<Value>) {
        self.oauth().insert(name.to_owned(), value.into());
    }
}

/// What is given up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Tokens,
    All,
}

pub struct SignIn {
    store: Arc<dyn Store>,
    settings: Settings,
    log: Logger,
    held: Mutex<Held>,
    /// One write after the other.
    writes: Queue<()>,
}

/// The parts of a client that its authorization server gets.
fn presented(client: &Fields, server: Option<&str>) -> Result<Fields, Failure> {
    let server = server.ok_or_else(|| Failure::new("MCP OAuth authorization server is unknown"))?;
    if let Some(bound) = text(client, "authorization_server") {
        let server = Url::parse(server).map_err(|_| wrong_address())?;
        if bound != server.as_str() {
            return Err(mismatch());
        }
    }
    let ours = ["authorization_server", "scope", "authorization_params"];
    let parts = client
        .iter()
        .filter(|(name, _)| !ours.contains(&name.as_str()));
    Ok(parts
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect())
}

fn of_default(client: &Client) -> Fields {
    let mut fields = Fields::from_iter([("client_id".to_owned(), client.id.as_str().into())]);
    let secret = client.secret.as_ref().map(Secret::reveal);
    let secret = secret.filter(|secret| !secret.is_empty());
    fields.extend(secret.map(|secret| ("client_secret".to_owned(), secret.into())));
    fields
}

/// The client that asks the authorization server: the person's own, the one that it registered, or
/// else the server's default. The one that began a sign-in ends it, even when an administrator
/// replaced the default meanwhile.
pub fn client_of(
    material: &Material,
    defaults: &Clients,
    endpoint: Option<&str>,
) -> Result<Option<Fields>, Failure> {
    if let Some(client) = material.client() {
        return presented(client, material.issuer()).map(Some);
    }
    let own = material.registered().cloned();
    Ok(own.or_else(|| defaults.serving(material, endpoint).map(of_default)))
}

/// What the tokens are for. A server may call itself by another name, but only by a good one.
pub fn resource_of(resource: Option<&str>, allow_private: bool) -> Option<Url> {
    let resource = resource.filter(|resource| !resource.is_empty())?;
    valid(resource, Allowed::new(allow_private)).ok()
}

/// Sets a parameter of an address in place of any of its name.
pub fn set_param(url: &mut Url, name: &str, value: &str) {
    let mut params: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let mut is_set = false;
    params.retain_mut(|(own, held)| {
        if own != name {
            return true;
        }
        let is_first = !is_set;
        if is_first {
            value.clone_into(held);
        }
        is_set = true;
        is_first
    });
    if !is_set {
        params.push((name.to_owned(), value.to_owned()));
    }
    url.query_pairs_mut().clear().extend_pairs(params);
}

fn param(url: &Url, name: &str) -> Option<String> {
    let mut params = url.query_pairs();
    let (_, value) = params.find(|(own, _)| own == name)?;
    Some(value.into_owned())
}

/// The words of a text. Space before or after them counts as an empty one.
fn split(text: &str) -> Vec<&str> {
    let mut words: Vec<&str> = text.split(js::is_space).collect();
    let last = words.len() - 1;
    let mut at = 0;
    words.retain(|word| {
        at += 1;
        !word.is_empty() || at == 1 || at > last
    });
    words
}

/// Asks for a refresh token as well. Servers do not name its scope among those of their tools, and
/// some give out none without it. Alone it would leave the tokens no other scope.
fn ask_offline(url: &mut Url, metadata: Option<&Fields>) {
    let mut supported = metadata
        .into_iter()
        .flat_map(|it| list(it, "scopes_supported"));
    let Some(scope) = param(url, "scope").filter(|scope| !scope.is_empty()) else {
        return;
    };
    let mut scopes = split(&scope);
    if supported.any(|scope| scope == OFFLINE) && !scopes.contains(&OFFLINE) {
        scopes.push(OFFLINE);
        set_param(url, "scope", &scopes.join(" "));
    }
}

impl SignIn {
    pub fn new(
        mut material: Material,
        store: Arc<dyn Store>,
        settings: Settings,
        log: Logger,
    ) -> Self {
        let grant = Grant::of(material.oauth.as_ref());
        if let Some(redirect) = &settings.redirect {
            let oauth = material.oauth.get_or_insert_default();
            oauth.insert("redirectUri".into(), redirect.as_str().into());
        }
        let held = Held {
            material,
            tokens: grant.tokens.is_some().then_some(1),
            oauth: 2,
            last: 2,
            seen: grant.key(),
            defer: settings.defer,
            served: None,
            renewal: None,
            leads_to: None,
        };
        Self {
            store,
            settings,
            log,
            held: Mutex::new(held),
            writes: Queue::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        hold(&self.held)
    }

    /// Everything it holds.
    pub fn material(&self) -> Material {
        self.held().material.clone()
    }

    /// Where the person has to go.
    pub fn leads_to(&self) -> Option<Url> {
        self.held().leads_to.clone()
    }

    pub fn redirect(&self) -> Option<String> {
        self.settings.redirect.clone().or_else(|| {
            let held = self.held();
            let redirect = held.material.oauth.as_ref()?.get("redirectUri")?;
            Some(redirect.as_str()?.to_owned()).filter(|redirect| !redirect.is_empty())
        })
    }

    /// Whether tokens are renewed where they are kept.
    pub fn renews(&self) -> bool {
        self.store.renews()
    }

    pub fn allows_private(&self) -> bool {
        self.settings.allow_private
    }

    pub fn state(&self) -> Option<&str> {
        self.settings.state.as_deref()
    }

    pub fn discovery(&self) -> Option<Fields> {
        self.held().material.discovery().cloned()
    }

    fn default_client<'a>(&'a self, material: &Material) -> Option<&'a Client> {
        let defaults = &self.settings.defaults;
        defaults.serving(material, self.settings.endpoint.as_deref())
    }

    /// Whether it uses a client that an administrator registered, with an address people come back
    /// to that cannot be changed here.
    pub fn uses_default(&self) -> bool {
        self.default_client(&self.held().material).is_some()
    }

    fn scope_of(&self, material: &Material) -> Option<String> {
        match material.client() {
            Some(client) => text(client, "scope").map(str::to_owned),
            None => self.default_client(material)?.scope.clone(),
        }
    }

    /// The scope that was set with the client.
    pub fn scope(&self) -> Option<String> {
        self.scope_of(&self.held().material)
    }

    /// What a server is told to register, or why it would not.
    pub fn about_us(&self) -> Result<Fields, Failure> {
        let redirect = self.redirect().ok_or_else(reauthorize)?;
        let address = Url::parse(&redirect).map_err(|_| wrong_address())?;
        let is_native = matches!(host_of(&address), "localhost" | "127.0.0.1");
        let held = self.held();
        let material = &held.material;
        let metadata = material.discovery();
        let metadata = metadata.and_then(|found| object(found, "authorizationServerMetadata"));
        let named = |name: &str| -> Vec<&str> {
            let named = metadata.into_iter().flat_map(|it| list(it, name));
            named.collect()
        };
        // Only a client that is about to be registered has to suit the server.
        let registers = material.client().is_none()
            && material.registered().is_none()
            && self.default_client(material).is_none();
        if registers && known(material.issuer()).restricted {
            return Err(Failure::new(NO_REGISTRATION));
        }
        let accepted = named("token_endpoint_auth_methods_supported");
        let proof = if registers && !accepted.is_empty() {
            let mut proofs = PROOFS.into_iter();
            let proof = proofs.find(|proof| accepted.contains(proof));
            // Without a word the server would register one that it does not accept.
            Some(proof.ok_or_else(|| {
                let accepted = accepted.join(", ");
                Failure::new(format!(
                    "{NO_REGISTRATION} with a client-authentication method this client can perform; it accepts only {accepted}"
                ))
            })?)
        } else {
            None
        };
        let grants = named("grant_types_supported");
        let grants = if grants.is_empty() || grants.contains(&"refresh_token") {
            json!(["authorization_code", "refresh_token"])
        } else {
            json!(["authorization_code"])
        };
        let kind = if is_native { "native" } else { "web" };
        let fields = [
            ("redirect_uris", Some(json!([redirect]))),
            ("client_name", Some("Rakazo".into())),
            ("grant_types", Some(grants)),
            ("response_types", Some(json!(["code"]))),
            ("token_endpoint_auth_method", proof.map(Value::from)),
            ("application_type", Some(kind.into())),
            ("scope", self.scope_of(material).map(Value::from)),
        ];
        let fields = fields.into_iter();
        Ok(fields
            .filter_map(|(name, value)| Some((name.to_owned(), value?)))
            .collect())
    }

    /// The client to ask as. The first server that a client goes to is the one it belongs to.
    pub fn client(&self) -> Result<Option<Fields>, Failure> {
        let mut held = self.held();
        let endpoint = self.settings.endpoint.as_deref();
        let client = client_of(&held.material, &self.settings.defaults, endpoint)?;
        let server = held.material.issuer().map(str::to_owned);
        if let Some(server) = server
            && let Some(Value::Object(client)) = held.material.fields.get_mut("oauthClient")
            && !is_given(client.get("authorization_server"))
        {
            let server = Url::parse(&server).map_err(|_| wrong_address())?;
            client.insert("authorization_server".into(), server.as_str().into());
        }
        Ok(client)
    }

    /// The client that the server registered for this sign-in, if any.
    pub fn registered(&self) -> Option<Fields> {
        self.held().material.registered().cloned()
    }

    /// From now on tokens are kept, and the rest unless it has to wait for them.
    pub fn completes(&self, waits_for_grant: bool) {
        self.held().defer = if waits_for_grant {
            Defer::BeforeGrant
        } else {
            Defer::Nothing
        };
    }

    /// Takes the server that another sign-in found for the same client, so that a code is only
    /// sent there.
    pub fn adopts(&self, stored: Option<&Fields>) {
        let mut held = self.held();
        let bound = stored.and_then(|stored| text(stored, "authorization_server"));
        if let Some(bound) = bound.filter(|_| is_same_client(held.material.client(), stored))
            && let Some(Value::Object(client)) = held.material.fields.get_mut("oauthClient")
        {
            client.insert("authorization_server".into(), bound.into());
        }
    }

    /// `is_issued` where a server just issued the tokens, which then replace any that are kept.
    async fn keep(&self, is_issued: bool) -> Result<(), Failure> {
        let (material, tokens, seen) = {
            let held = self.held();
            let is_deferred = match held.defer {
                Defer::Nothing => false,
                Defer::BeforeGrant => !is_issued,
                Defer::All => true,
            };
            if is_deferred {
                return Ok(());
            }
            let seen = (!is_issued).then(|| held.seen.clone());
            (held.material.clone(), held.tokens, seen)
        };
        let _turn = self.writes.lock().await;
        let own = Grant::of(material.oauth.as_ref()).key();
        let kept = self.store.keep(material, seen).await;
        let kept = kept.map_err(|failure| {
            if refuses_credential(&failure) || failure.is(REFUSED) {
                return failure;
            }
            Failure::named(STORE, "Could not save MCP OAuth state").caused_by(failure)
        })?;
        let mut held = self.held();
        held.seen = kept.as_ref().map_or(own, Grant::key);
        if let Some(kept) = kept
            && held.material.oauth.is_some()
            && held.tokens == tokens
        {
            held.put(kept);
        }
        Ok(())
    }

    /// Keeps the client that a server registered, or the one that was asked as and the server it
    /// belongs to.
    pub async fn save_client(&self, client: Fields) -> Result<(), Failure> {
        {
            let mut held = self.held();
            // An administrator's client stays where it is, or a new secret would not reach here.
            let default = self.default_client(&held.material);
            if default.is_some_and(|own| text(&client, "client_id") == Some(&own.id)) {
                return Ok(());
            }
            held.set("clientInformation", client);
        }
        self.keep(false).await
    }

    pub async fn save_discovery(&self, found: Fields) -> Result<(), Failure> {
        self.held().set("discoveryState", found);
        self.keep(false).await
    }

    pub async fn save_verifier(&self, verifier: &str) -> Result<(), Failure> {
        self.held().set("codeVerifier", verifier);
        self.keep(false).await
    }

    pub fn verifier(&self) -> Result<String, Failure> {
        let held = self.held();
        let oauth = held.material.oauth.as_ref();
        let verifier = oauth.and_then(|oauth| text(oauth, "codeVerifier"));
        let verifier = verifier.map(str::to_owned);
        verifier.ok_or_else(|| Failure::new("OAuth PKCE verifier is missing"))
    }

    pub async fn save_tokens(&self, tokens: Fields) -> Result<(), Failure> {
        {
            let mut held = self.held();
            let served = held.served.as_ref();
            if served.is_some_and(|(id, served)| held.tokens == Some(*id) && *served == tokens) {
                return Ok(());
            }
            held.oauth();
            held.put(Grant {
                tokens: Some(tokens),
                obtained_at: Some(now().into()),
            });
        }
        self.keep(true).await
    }

    pub async fn give_up(&self, ended: Ended) -> Result<(), Failure> {
        let redirect = self.redirect();
        {
            let mut held = self.held();
            match ended {
                Ended::Tokens => held.put(Grant::default()),
                Ended::All => {
                    held.material.oauth = redirect.map(|redirect| {
                        Fields::from_iter([("redirectUri".to_owned(), redirect.into())])
                    });
                    held.tokens = None;
                    held.oauth = held.next();
                }
            }
        }
        self.keep(false).await
    }

    /// Renews the grant. All who want that at once share it.
    async fn renew(&self) -> Result<(), Failure> {
        let renewal = {
            let mut held = self.held();
            match &held.renewal {
                Some(renewal) => renewal.clone(),
                None => {
                    let tokens = held.material.tokens();
                    let token = tokens.and_then(|tokens| text(tokens, "refresh_token"));
                    let Some(token) = token.filter(|_| self.renews()) else {
                        return Ok(());
                    };
                    let work = self.store.renew(token.to_owned());
                    let renewal = Renewal {
                        id: held.next(),
                        oauth: held.oauth,
                        tokens: held.tokens,
                        work: work.shared(),
                    };
                    held.renewal = Some(renewal.clone());
                    renewal
                }
            }
        };
        let Renewal {
            id,
            oauth,
            tokens,
            work,
        } = renewal;
        let renewed = work.await;
        let mut held = self.held();
        if held
            .renewal
            .as_ref()
            .is_some_and(|renewal| renewal.id == id)
        {
            held.renewal = None;
        }
        // What came meanwhile is newer than the grant that was renewed.
        let is_same = held.oauth == oauth && held.tokens == tokens;
        match renewed {
            Ok(grant) => {
                if is_same {
                    held.seen = grant.key();
                    held.put(grant);
                }
                Ok(())
            }
            Err(failure) => {
                if is_same && refuses_credential(&failure) {
                    held.put(Grant::default());
                }
                Err(failure)
            }
        }
    }

    /// The tokens, renewed before they end. Some servers answer nothing that tells them to be
    /// over. Tokens that cannot be renewed for now may still do.
    pub async fn tokens(&self) -> Option<Fields> {
        let is_over = self.held().material.oauth.as_ref().is_some_and(is_over);
        if is_over {
            let renewed = async {
                self.renew().await.map_err(|failure| match failure.kind {
                    Kind::Aborted => failure,
                    _ => {
                        let reason = error_code(&failure).unwrap_or(name(&failure));
                        Failure::new(format!("MCP token renewal failed ({reason})"))
                    }
                })
            };
            self.log
                .best_effort("renew MCP access token", renewed)
                .await;
        }
        self.held().material.tokens().cloned()
    }

    /// The token that requests to the tool server carry.
    pub async fn token(&self) -> Option<Secret> {
        let tokens = self.tokens().await?;
        let token = tokens.get("access_token")?.as_str()?;
        Some(Secret::new(token.to_owned()))
    }

    /// Answers a flow that wants its refresh token spent. That happens in the store alone, so that
    /// no process spends one which another has replaced.
    pub async fn renewed(&self, refresh_token: &str) -> Result<Fields, Failure> {
        let held = {
            let held = self.held();
            let tokens = held.material.tokens();
            tokens.and_then(|tokens| text(tokens, "refresh_token")) == Some(refresh_token)
        };
        // Others may have renewed it already.
        if held && self.renew().await.is_err() {
            return Err(error(BUSY, ""));
        }
        let mut held = self.held();
        let tokens = held.material.tokens().cloned();
        held.served = held.tokens.zip(tokens.clone());
        tokens.ok_or_else(|| error(INVALID_GRANT, ""))
    }

    /// The server refused a token that should still be good: gets another, or gives it up so that
    /// people see that they have to sign in.
    pub async fn replace_refused(&self) -> Result<(), Failure> {
        let before = self.held().tokens;
        self.renew().await?;
        if before.is_some() && self.held().tokens == before {
            self.give_up(Ended::Tokens).await?;
        }
        // Another process may have kept new ones meanwhile.
        let now = self.held().tokens;
        if now.is_some() && now != before {
            return Ok(());
        }
        Err(reauthorize())
    }

    /// Sends the person to the authorization server, or fails where nobody is there.
    pub async fn send_to(&self, url: &Url) -> Result<(), Failure> {
        if !self.settings.asks_person {
            self.give_up(Ended::Tokens).await?;
            return Err(reauthorize());
        }
        let allowed = Allowed {
            local_http: true,
            private: self.settings.allow_private,
            length: LONGEST,
        };
        let url = valid(url.as_str(), allowed);
        let mut url = url.map_err(|failure| refused(failure.message.clone()).caused_by(failure))?;
        let mut held = self.held();
        let material = &held.material;
        let (own, further) = match material.client() {
            Some(client) => (
                text(client, "authorization_params"),
                known(material.issuer()).params,
            ),
            None => {
                let default = self.default_client(material);
                (default.and_then(|client| client.params.as_deref()), None)
            }
        };
        let further = own.filter(|own| !own.is_empty()).or(further);
        let further = params(further.unwrap_or_default()).map_err(|name| {
            let message = "is set by the OAuth flow and cannot be an extra parameter";
            Failure::new(format!("{name} {message}"))
        })?;
        for (name, value) in further {
            if param(&url, &name).is_none() {
                set_param(&mut url, &name, &value);
            }
        }
        if self.settings.another_account && known(material.issuer()).picks_account {
            let prompt = param(&url, "prompt").unwrap_or_default();
            let mut prompts: Vec<&str> = Vec::new();
            for one in split(&prompt).into_iter().chain(["select_account"]) {
                if !one.is_empty() && one != "none" && !prompts.contains(&one) {
                    prompts.push(one);
                }
            }
            set_param(&mut url, "prompt", &prompts.join(" "));
        }
        let metadata = material.discovery();
        let metadata = metadata.and_then(|found| object(found, "authorizationServerMetadata"));
        ask_offline(&mut url, metadata);
        if url.as_str().len() > LONGEST {
            let message = format!("MCP authorization URL exceeds {LONGEST} characters");
            return Err(refused(message));
        }
        held.leads_to = Some(url);
        Ok(())
    }
}
