//! What a person enters to connect a tool server, and how it changes what is kept for the server.
//! Mirrors `apps/api/src/integrations/mcp-material.ts`, `buildMcpCredentialBlob` in
//! `packages/adapters/src/mcp/mcp-server-tool.ts` and `assertMcpOAuthTemplates` in
//! `apps/api/src/integrations/mcp-servers.ts`.

use rakazo_core::js::json_text;
use serde_json::{Map, Value, json};
use url::Url;

use crate::oauth::material::{Fields, Material, is_given, object, text};
use crate::oauth::secrets::references;

/// How a server is reached.
#[derive(Clone)]
pub enum Reached {
    At {
        /// The older transport, whose answers come over a stream of events of their own.
        events: bool,
        endpoint: String,
        headers: Fields,
    },
    /// As a command on this machine.
    With {
        command: String,
        args: Vec<String>,
        env: Fields,
        /// Nothing keeps those that are stored.
        files: Option<Fields>,
    },
}

/// The client that the person registered with the server's authorization server.
#[derive(Clone, Default)]
pub enum Client {
    /// The one that is kept stays.
    #[default]
    Same,
    None,
    /// Its parts are named as they came.
    Given(Fields),
}

/// A connection as a person entered it, which was checked before.
#[derive(Clone)]
pub struct Settings {
    pub reached: Reached,
    pub secret: Option<String>,
    pub client: Client,
    /// Whether the credentials that are not a sign-in's are dropped.
    pub clears: bool,
}

/// What an update does to what is kept.
#[derive(Clone, PartialEq)]
pub enum Update {
    Keep,
    /// Nothing in it means that nothing is kept any more.
    Store(Material),
}

/// How a server is reached now.
pub struct Now<'a> {
    pub transport: &'a str,
    pub command: Option<&'a str>,
}

/// An address in the one spelling that is stored.
fn spelled(address: &str) -> String {
    Url::parse(address).map_or_else(|_| address.to_owned(), String::from)
}

fn has_entries(of: Option<&Value>) -> bool {
    match of {
        Some(Value::Object(entries)) => !entries.is_empty(),
        Some(Value::Array(entries)) => !entries.is_empty(),
        _ => false,
    }
}

/// The client as it is kept, of the parts that are given.
fn client_of(id: &str, [secret, scope, params, server]: [Option<Value>; 4]) -> Map<String, Value> {
    let mut client = Fields::from_iter([("client_id".to_owned(), id.into())]);
    for (name, value) in [
        ("client_secret", secret),
        ("scope", scope),
        ("authorization_params", params),
        ("authorization_server", server),
    ] {
        if let Some(value) = value.filter(|value| is_given(Some(value))) {
            client.insert(name.into(), value);
        }
    }
    client
}

/// The client that an update asks for, unless that changes nothing. One sent again keeps what it
/// leaves out, which nobody can read back, unless it goes to another authorization server.
fn next_client(kept: Option<&Fields>, asked: &Client) -> Option<Option<Fields>> {
    let asked = match asked {
        Client::Same => return None,
        Client::None => return kept.is_some().then_some(None),
        Client::Given(asked) => asked,
    };
    let part = |name: &str| kept.and_then(|kept| kept.get(name)).cloned();
    let id = text(asked, "clientId").unwrap_or_default();
    let is_same = part("client_id").as_ref().and_then(Value::as_str) == Some(id);
    let server = text(asked, "authorizationServer").map(|server| Value::from(spelled(server)));
    let bound = part("authorization_server");
    let stays = server.is_none() || server == bound;
    let inherited = |name: &str| part(name).filter(|_| is_same && stays);
    let secret = asked.get("clientSecret").cloned();
    let secret = secret.or_else(|| inherited("client_secret"));
    // An empty one clears what is kept.
    let entered = |name: &str, kept: &str| match asked.get(name) {
        Some(value) => Some(value.clone()).filter(|value| is_given(Some(value))),
        None => inherited(kept),
    };
    let scope = entered("scope", "scope");
    let params = entered("authorizationParams", "authorization_params");
    let unchanged = is_same
        && stays
        && secret == part("client_secret")
        && scope == part("scope")
        && params == part("authorization_params");
    if unchanged {
        return None;
    }
    let server = server.or_else(|| inherited("authorization_server"));
    Some(Some(client_of(id, [secret, scope, params, server])))
}

impl Settings {
    /// Reads what was entered. It was checked before, so what is no text is not there.
    pub fn read(entered: &Fields) -> Self {
        let object = |name: &str| object(entered, name).cloned();
        let word = |name: &str| text(entered, name).unwrap_or_default().to_owned();
        let transport = text(entered, "transport").unwrap_or_default();
        let reached = if transport == "stdio" {
            let args = entered.get("args").and_then(Value::as_array);
            let args = args.into_iter().flatten().filter_map(Value::as_str);
            Reached::With {
                command: word("command"),
                args: args.map(str::to_owned).collect(),
                env: object("env").unwrap_or_default(),
                files: object("files"),
            }
        } else {
            Reached::At {
                events: transport == "sse",
                endpoint: word("endpoint"),
                headers: object("headers").unwrap_or_default(),
            }
        };
        Self {
            reached,
            secret: text(entered, "secret").map(str::to_owned),
            client: match entered.get("oauthClient") {
                None => Client::Same,
                Some(Value::Object(client)) => Client::Given(client.clone()),
                Some(_) => Client::None,
            },
            clears: entered.get("clearCredential") == Some(&Value::Bool(true)),
        }
    }

    pub fn transport(&self) -> &'static str {
        match self.reached {
            Reached::At { events: false, .. } => "streamable_http",
            Reached::At { events: true, .. } => "sse",
            Reached::With { .. } => "stdio",
        }
    }

    pub fn endpoint(&self) -> Option<&str> {
        match &self.reached {
            Reached::At { endpoint, .. } => Some(endpoint),
            Reached::With { .. } => None,
        }
    }

    pub fn command(&self) -> Option<&str> {
        match &self.reached {
            Reached::At { .. } => None,
            Reached::With { command, .. } => Some(command),
        }
    }

    /// The authorization server that a command's client names, as it has no address to ask for it.
    pub fn authorization_server(&self) -> Option<&str> {
        match (&self.reached, &self.client) {
            (Reached::With { .. }, Client::Given(client)) => text(client, "authorizationServer"),
            _ => None,
        }
    }

    /// The values and files a command gets, by the names they are shown under.
    pub fn given(&self) -> (Fields, Fields) {
        match &self.reached {
            Reached::At { .. } => Default::default(),
            Reached::With { env, files, .. } => (env.clone(), files.clone().unwrap_or_default()),
        }
    }

    pub fn has_args(&self) -> bool {
        matches!(&self.reached, Reached::With { args, .. } if !args.is_empty())
    }

    /// What is kept for a new server, unless it has no credentials.
    pub fn material(&self) -> Option<Material> {
        let (env, files) = self.given();
        let (args, headers) = match &self.reached {
            Reached::At { headers, .. } => (Vec::new(), headers.clone()),
            Reached::With { args, .. } => (args.clone(), Fields::default()),
        };
        let client = match &self.client {
            Client::Given(client) => Some(client),
            _ => None,
        };
        if self.secret.is_none()
            && client.is_none()
            && args.is_empty()
            && [&env, &files, &headers].iter().all(|of| of.is_empty())
        {
            return None;
        }
        let mut fields = Fields::new();
        fields.extend(self.secret.clone().map(|it| ("secret".into(), it.into())));
        fields.insert("env".into(), env.into());
        fields.insert("headers".into(), headers.into());
        if !files.is_empty() {
            fields.insert("files".into(), files.into());
        }
        if !args.is_empty() {
            fields.insert("args".into(), args.into());
        }
        if let Some(client) = client {
            let part = |name: &str| client.get(name).cloned();
            let server = text(client, "authorizationServer").map(|it| spelled(it).into());
            let parts = [
                part("clientSecret"),
                part("scope"),
                part("authorizationParams"),
                server,
            ];
            let id = text(client, "clientId").unwrap_or_default();
            fields.insert("oauthClient".into(), client_of(id, parts).into());
        }
        Some(Material {
            fields,
            oauth: None,
        })
    }

    /// The client after the update, unless it stays. On a move, one that was entered starts afresh
    /// at the new address. One that was not stays only where it is bound to its own authorization
    /// server: else it would bind to the new address's, which never issued it.
    fn client(&self, kept: &Material, moves: bool) -> Option<Option<Fields>> {
        let client = kept.client();
        if !moves || client.is_none() {
            return next_client(client, &self.client);
        }
        match &self.client {
            Client::Given(_) => Some(next_client(None, &self.client).flatten()),
            Client::None => Some(None),
            Client::Same => client
                .and_then(|client| text(client, "authorization_server"))
                .is_none()
                .then_some(None),
        }
    }

    /// What the update keeps. All headers and values are replaced, but files stay when none are
    /// sent, as arguments do for the same command. What was entered for one address is never sent
    /// to another, so that a move drops the credentials of the old one.
    pub fn update(&self, kept: &Material, moves: bool, changes_command: bool) -> Update {
        let client = self.client(kept, moves);
        let had_sign_in = kept.oauth.is_some();
        let mut material = kept.clone();
        // Tokens are issued to one client, so another one has to sign in again.
        let ends = moves || client.is_some();
        let ended = client.is_some() || (moves && had_sign_in);
        if ends {
            material.oauth = None;
        }
        if let Some(client) = client {
            match client {
                Some(client) => material.fields.insert("oauthClient".into(), client.into()),
                None => material.fields.shift_remove("oauthClient"),
            };
        }
        let holds = material.holds_credential();
        let stored = |name: &str| object(&material.fields, name).cloned();
        let (files, args) = (stored("files"), material.fields.get("args").cloned());
        let args: Option<Value> = match &self.reached {
            Reached::At { .. } => None,
            Reached::With { args: next, .. } if !next.is_empty() || changes_command => {
                Some(json!(next))
            }
            Reached::With { .. } => args,
        };
        let args = args.filter(|args| has_entries(Some(args)));
        if self.clears {
            let mut fields = Fields::new();
            fields.extend(args.map(|args| ("args".into(), args)));
            let client = material.client().cloned();
            fields.extend(client.map(|client| ("oauthClient".into(), client.into())));
            let oauth = material.oauth;
            return Update::Store(Material { fields, oauth });
        }
        // Nobody reads stored values back, so that a blank one keeps what is stored under its name.
        let filled = |next: &Fields, name: &str| -> Fields {
            let stored = stored(name).filter(|_| !moves).unwrap_or_default();
            let filled = next.iter().map(|(name, value)| {
                let kept = stored.get(name).filter(|kept| !kept.is_null());
                let kept = kept.filter(|_| !is_given(Some(value)));
                (name.clone(), kept.unwrap_or(value).clone())
            });
            filled.collect()
        };
        let (env, headers, files) = match &self.reached {
            Reached::At { headers, .. } => {
                let mut headers = filled(headers, "headers");
                if moves {
                    headers.retain(|_, value| is_given(Some(value)));
                }
                (None, Some(headers), None)
            }
            Reached::With {
                env, files: next, ..
            } => {
                let next = next.as_ref().map(|next| filled(next, "files"));
                (Some(filled(env, "env")), None, next.or(files))
            }
        };
        let files = files.filter(|files| !files.is_empty());
        let is_some = |of: &Option<Fields>| of.as_ref().is_some_and(|of| !of.is_empty());
        let supplies = self.secret.is_some()
            || args.is_some()
            || is_some(&env)
            || is_some(&headers)
            || files.is_some();
        if !holds && !supplies {
            // A row of only empty containers is no credential, but still reads as one, so that it
            // goes.
            let is_empty_row = ["env", "headers", "files"];
            if is_empty_row.iter().any(|it| kept.fields.contains_key(*it)) {
                return Update::Store(Material::default());
            }
            material.fields.shift_remove("args");
            return match ended {
                true => Update::Store(material),
                false => Update::Keep,
            };
        }
        let mut next = material;
        next.fields.shift_remove("files");
        next.fields.shift_remove("args");
        if moves {
            // Another transport is another address, where the old one's credentials do not go.
            next.fields.shift_remove("secret");
            next.fields.shift_remove(match self.reached {
                Reached::At { .. } => "env",
                Reached::With { .. } => "headers",
            });
        }
        for (name, value) in [
            ("args", args),
            ("secret", self.secret.clone().map(Value::from)),
            ("env", env.map(Value::from)),
            ("headers", headers.map(Value::from)),
            ("files", files.map(Value::from)),
        ] {
            if let Some(value) = value {
                next.fields.insert(name.into(), value);
            }
        }
        // Nothing in them is no credential.
        for name in ["env", "headers"] {
            if matches!(next.fields.get(name), Some(Value::Object(of)) if of.is_empty()) {
                next.fields.shift_remove(name);
            }
        }
        Update::Store(next)
    }

    /// Whether the update sends what the server gets to somewhere new. A Space allows a server by
    /// its id, so that one that moved is a new tool.
    pub fn moves(&self, now: &Now<'_>, kept: &Material, update: &Update, moves: bool) -> bool {
        if moves || self.transport() != now.transport || self.command() != now.command {
            return true;
        }
        let Reached::With { args, .. } = &self.reached else {
            return false;
        };
        let text = |value: Option<&Value>| match value {
            None | Some(Value::Null) => "{}".to_owned(),
            Some(value) => json_text(value),
        };
        if !args.is_empty() && json_text(args) != text(kept.fields.get("args")) {
            return true;
        }
        let Update::Store(next) = update else {
            return false;
        };
        let differs = |name: &str| text(next.fields.get(name)) != text(kept.fields.get(name));
        let server = |of: &Material| {
            let server = of.client()?.get("authorization_server");
            server.cloned()
        };
        differs("env") || differs("files") || server(next) != server(kept)
    }
}

/// What is wrong with the values and files of a command, which name what they take from its
/// sign-in.
pub fn wrong_references(env: &Fields, files: &Fields, has_client: bool) -> Option<String> {
    if let Some(name) = files.keys().find(|name| env.contains_key(*name)) {
        let twice = "is set as both an environment variable and a credential file";
        return Some(format!("{name} {twice}"));
    }
    let env = env.iter().map(|it| ("Environment variable", it));
    let files = files.iter().map(|it| ("Credential file", it));
    env.chain(files).find_map(|(kind, (name, value))| {
        let (known, unknown) = references(value.as_str().unwrap_or_default());
        if let Some(field) = unknown.first() {
            let what = format!("references unknown OAuth field {{{{oauth.{field}}}}}");
            return Some(format!("{kind} {name} {what}"));
        }
        let field = known.first().filter(|_| !has_client)?;
        let what = format!("uses {{{{oauth.{field}}}}}, which needs an OAuth client");
        Some(format!("{kind} {name} {what}"))
    })
}
