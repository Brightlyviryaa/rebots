//! Clients an administrator registered with authorization servers for everyone who signs in to a
//! tool server here. Mirrors `packages/adapters/src/mcp/oauth/mcp-oauth-default-clients.ts`.

use rakazo_core::js::{json_text, length, parse_json, trim};
use rakazo_core::secrets::Secret;
use serde_json::json;
use url::Url;
use url::form_urlencoded::parse as parse_query;

use super::material::{Fields, Material, object, text};

/// A shorter secret can be part of unrelated text, which hiding it would spoil.
const SHORTEST_SECRET: usize = 8;
const LONGEST_PARAMS: usize = 1000;
/// What the sign-in sets itself.
const FLOW_PARAMS: [&str; 8] = [
    "response_type",
    "client_id",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
    "resource",
];

#[derive(Clone)]
pub struct Client {
    pub id: String,
    pub secret: Option<Secret>,
    pub scope: Option<String>,
    pub params: Option<String>,
    /// The origins of the servers that may use it.
    pub servers: Vec<String>,
}

/// The clients by the address of their authorization server.
#[derive(Clone, Default)]
pub struct Clients(pub Vec<(String, Client)>);

/// An https address without credentials, query or fragment.
fn plain(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let is_plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty);
    is_plain.then_some(url)
}

fn origin(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    Some(url.origin().ascii_serialization())
}

/// Reads further parameters of a sign-in, or gives the name of one that the sign-in sets itself.
pub fn params(text: &str) -> Result<Vec<(String, String)>, String> {
    let text = trim(text);
    let text = text.strip_prefix('?').unwrap_or(text);
    let mut params: Vec<(String, String)> = Vec::new();
    for (name, value) in parse_query(text.as_bytes()) {
        if FLOW_PARAMS.contains(&name.as_ref()) {
            return Err(name.into_owned());
        }
        match params.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) => *known = value.into_owned(),
            None => params.push((name.into_owned(), value.into_owned())),
        }
    }
    Ok(params)
}

impl Client {
    /// The client, or what is wrong with it, which never repeats what was written.
    fn read(given: &serde_json::Value) -> Result<Self, String> {
        let serde_json::Value::Object(fields) = given else {
            return Err("Invalid input: expected object".into());
        };
        let mut problems = Vec::new();
        let mut text = |name: &str, required: bool| match fields.get(name) {
            Some(serde_json::Value::String(text)) => Some(text.clone()),
            None if !required => None,
            _ => {
                problems.push(format!("{name}: Invalid input: expected string"));
                None
            }
        };
        let id = text("client_id", true).map(|id| trim(&id).to_owned());
        let secret = text("client_secret", false);
        let scope = text("scope", false).map(|scope| trim(&scope).to_owned());
        let params = text("authorization_params", false);
        for (name, value) in [("client_id", &id), ("scope", &scope)] {
            if value.as_ref().is_some_and(String::is_empty) {
                let least = "Too small: expected string to have >=1 characters";
                problems.push(format!("{name}: {least}"));
            }
        }
        if secret
            .as_ref()
            .is_some_and(|secret| length(secret) < SHORTEST_SECRET)
        {
            problems.push(format!(
                "client_secret: Too small: expected string to have >={SHORTEST_SECRET} characters"
            ));
        }
        if let Some(params) = &params {
            if length(params) > LONGEST_PARAMS {
                problems.push(format!(
                    "authorization_params: Too big: expected string to have <={LONGEST_PARAMS} characters"
                ));
            }
            if self::params(params).is_err() {
                problems.push(
                    "authorization_params: must not set the OAuth flow's own parameters".into(),
                );
            }
        }
        let servers = fields.get("servers").and_then(|servers| servers.as_array());
        let servers = servers.and_then(|servers| {
            let texts = servers
                .iter()
                .map(|server| Some(server.as_str()?.to_owned()));
            texts.collect::<Option<Vec<_>>>()
        });
        match &servers {
            None => problems.push("servers: Invalid input: expected array of strings".into()),
            Some(servers) if servers.is_empty() => {
                problems.push("servers: Too small: expected array to have >=1 items".into());
            }
            Some(_) => {}
        }
        let known = [
            "client_id",
            "client_secret",
            "scope",
            "authorization_params",
            "servers",
        ];
        let unknown = fields.keys().filter(|name| !known.contains(&name.as_str()));
        problems.extend(unknown.map(|name| format!("Unrecognized key: {}", json_text(name))));
        match (id, servers) {
            (Some(id), Some(servers)) if problems.is_empty() => Ok(Self {
                id,
                secret: secret.map(Secret::new),
                scope,
                params,
                servers,
            }),
            _ => Err(problems.join("; ")),
        }
    }

    fn stored(&self) -> serde_json::Value {
        let secret = self.secret.as_ref().map(Secret::reveal);
        let given = [
            ("client_id", Some(json!(self.id))),
            ("client_secret", secret.map(|secret| json!(secret))),
            ("scope", self.scope.as_ref().map(|scope| json!(scope))),
            (
                "authorization_params",
                self.params.as_ref().map(|params| json!(params)),
            ),
            ("servers", Some(json!(self.servers))),
        ];
        let given = given.into_iter();
        let given = given.filter_map(|(name, value)| Some((name.to_owned(), value?)));
        serde_json::Value::Object(given.collect())
    }
}

impl Clients {
    /// Reads them from the environment or an administrator's copy. What is wrong with them is said
    /// without repeating a value, as they hold secrets.
    pub fn parse(raw: &str, source: &str) -> Result<Self, String> {
        if trim(raw).is_empty() {
            return Ok(Self::default());
        }
        let Ok(serde_json::Value::Object(given)) = parse_json(raw) else {
            return Err(format!(
                "{source} must be a JSON object keyed by authorization server issuer"
            ));
        };
        let mut clients: Vec<(String, Client)> = Vec::with_capacity(given.len());
        for (issuer, client) in &given {
            let issuer = plain(issuer).map(String::from).ok_or_else(|| {
                format!(
                    "{source} keys must be https issuer URLs without credentials, query or fragment"
                )
            })?;
            let entry = format!("{source} entry {}", json_text(&issuer));
            let mut client =
                Client::read(client).map_err(|problems| format!("{entry}: {problems}"))?;
            let mut origins: Vec<String> = Vec::with_capacity(client.servers.len());
            for server in &client.servers {
                let url = plain(server).filter(|url| {
                    let host = url.host_str().unwrap_or_default();
                    url.path() == "/" && !host.contains('*')
                });
                let origin = url.map(|url| url.origin().ascii_serialization());
                let origin = origin.ok_or_else(|| {
                    format!(
                        "{entry}: servers must be https origins without credentials, path, query or fragment"
                    )
                })?;
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
            }
            client.servers = origins;
            if clients.iter().any(|(known, _)| *known == issuer) {
                return Err(format!(
                    "{source} lists {} more than once",
                    json_text(&issuer)
                ));
            }
            clients.push((issuer, client));
        }
        Ok(Self(clients))
    }

    pub fn stored(&self) -> serde_json::Value {
        let clients = self.0.iter();
        let clients = clients.map(|(issuer, client)| (issuer.clone(), client.stored()));
        serde_json::Value::Object(clients.collect())
    }

    /// The one for this server and the authorization server that discovery found, so that its
    /// secret goes nowhere else. A server that answered discovery itself has not proved that it
    /// speaks for another one: where it names itself as what takes the secret, there is none.
    fn matching(&self, discovery: &Fields, server: &str) -> Option<&Client> {
        let issuer = Url::parse(text(discovery, "authorizationServerUrl")?).ok()?;
        let mut clients = self.0.iter();
        let (_, client) = clients.find(|(known, _)| *known == issuer.as_str())?;
        if !client.servers.iter().any(|own| own == server) {
            return None;
        }
        let token = object(discovery, "authorizationServerMetadata");
        let token = token.and_then(|metadata| text(metadata, "token_endpoint"));
        let is_own = token.and_then(origin).as_deref() == Some(server);
        (!is_own || issuer.origin().ascii_serialization() == server).then_some(client)
    }

    /// The one a sign-in uses: only where the person entered none and the server registered none.
    /// A server that is a command has no endpoint, and so gets none.
    pub fn serving(&self, material: &Material, endpoint: Option<&str>) -> Option<&Client> {
        if material.client().is_some() || material.registered().is_some() {
            return None;
        }
        self.matching(material.discovery()?, &origin(endpoint?)?)
    }

    /// Whether one can supply the client for a server with these credentials: one of its
    /// authorization server once discovery found that, and until then any that lists the server.
    pub fn apply(&self, material: &Material, endpoint: Option<&str>) -> bool {
        let found = material.discovery();
        match found.filter(|found| text(found, "authorizationServerUrl").is_some()) {
            Some(found) => {
                let server = endpoint.and_then(origin);
                server.is_some_and(|server| self.matching(found, &server).is_some())
            }
            None => self.lists(endpoint),
        }
    }

    /// Whether any of them lists the server. What signs people in to it must then come from the
    /// authorization server itself: the tool server could name anyone to receive the secret.
    pub fn lists(&self, endpoint: Option<&str>) -> bool {
        let Some(server) = endpoint.and_then(origin) else {
            return false;
        };
        let mut clients = self.0.iter();
        clients.any(|(_, client)| client.servers.contains(&server))
    }

    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        let clients = self.0.iter();
        clients.filter_map(|(_, client)| Some(client.secret.as_ref()?.reveal()))
    }
}
