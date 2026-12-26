//! Saves other settings for a tool server, and which bots use it. Mirrors `updateMcpServer` in
//! `apps/api/src/routes/mcp.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::columns::Columns;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::text::stored_name;
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::oauth::material::{Fields, Material, is_given, object, text};
use rakazo_mcp::settings::{Client, Now, Reached, Settings, Update};
use serde_json::json;

use super::address::{check, check_command, check_command_admin};
use super::app_card::{self, Card};
use super::assignments::choose;
use super::cards::{Told, lock_assignments, tell};
use super::create::{Config, assert_unshared, check_references, name_taken, names, spelled};
use super::kept::{Owner, Sealed, locked, sealed};
use super::moves::{self, Move, at_server};
use super::sign_in::SignIn;
use super::{Server, probe};
use crate::availability::{Availability, Kind as Named, require_free_name};
use crate::integrations::permits;
use crate::organizations::{lock, managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;
use crate::threads::locking;

/// How often others may be first before the save is given up.
const ATTEMPTS: usize = 5;

/// Ids without the ones that come again.
pub fn once(asked: &Value) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in asked.as_array().unwrap_or_default() {
        let id = id.as_str().unwrap_or_default();
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }
    ids
}

/// Which bots use a server.
pub struct Access {
    pub all_bots: bool,
    pub bots: Vec<String>,
}

impl Access {
    pub fn read(access: &Value) -> Self {
        Self {
            all_bots: access.at("allBots").is_truthy(),
            bots: once(access.at("botIds")),
        }
    }
}

enum Edit {
    Settings {
        config: Box<Config>,
        /// The revision the member saw.
        expected: Option<f64>,
        /// The card from which they came here.
        card: Option<Card>,
    },
    /// Only another secret.
    Secret(String),
}

pub struct Asked<'a> {
    id: &'a str,
    edit: Edit,
    access: Option<Access>,
}

impl<'a> Asked<'a> {
    pub fn read(input: &'a Value, access: Option<Access>) -> Self {
        let edit = match input.at("config").as_object() {
            Some(_) => Edit::Settings {
                config: Box::new(Config::read(input.at("config"))),
                expected: input.at("expectedRevision").as_number(),
                card: Card::read(input.at("card")),
            },
            None => Edit::Secret(given(input, "secret").to_owned()),
        };
        Self {
            id: given(input, "id"),
            edit,
            access,
        }
    }
}

/// A save as it was prepared, for the server as it was then.
struct Prepared {
    existing: Server,
    /// Its credentials then.
    stored: Option<Sealed>,
    config: Config,
    update: Update,
    /// Whether what the server gets goes somewhere new.
    is_moved: bool,
    changes_address: bool,
    moves: Option<Vec<Move>>,
    /// What takes the place of its credentials.
    next: Option<Sealed>,
}

struct Saved {
    server: Server,
    events: Vec<Told>,
    moved: Vec<Server>,
}

fn conflict(message: &str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

/// What only another secret means as settings: all the others stay.
fn with_secret(existing: &Server, kept: &Material, secret: &str) -> Config {
    let headers = object(&kept.fields, "headers").cloned();
    Config {
        slug: existing.slug.clone(),
        name: existing.name.clone(),
        description: existing.description.clone(),
        enabled: existing.enabled,
        verbatim: Some(existing.verbatim),
        settings: Settings {
            reached: Reached::At {
                events: existing.transport == "sse",
                endpoint: existing.endpoint.clone().unwrap_or_default(),
                headers: headers.unwrap_or_default(),
            },
            secret: Some(secret.to_owned()),
            client: Client::Same,
            clears: false,
        },
    }
}

impl Asked<'_> {
    async fn config(&self, existing: &Server, kept: &Material) -> Result<Config, Error> {
        match &self.edit {
            Edit::Settings { config, .. } => {
                let mut config = Config::clone(config);
                at_server(existing, &mut config.settings)?;
                Ok(config)
            }
            Edit::Secret(_) if existing.is_local() => {
                let message = "A remote MCP server is required";
                Err(ClientError::new(Kind::BadRequest, message).into())
            }
            Edit::Secret(secret) => Ok(with_secret(existing, kept, secret)),
        }
    }

    async fn prepare(&self, call: &Call, organization: Option<&str>) -> Result<Prepared, Error> {
        let (db, actor) = (&call.db, &call.actor);
        let existing = Server::changeable(db, actor, self.id, organization).await?;
        let existing = existing.ok_or(Error::Missing)?;
        if let Edit::Settings {
            expected: Some(expected),
            ..
        } = &self.edit
            && *expected != f64::from(existing.revision)
        {
            let message = "This server changed. Reopen it to edit credential files.";
            return Err(conflict(message));
        }
        let stored = match &existing.secret {
            Some(secret) => sealed(db, actor, secret).await?,
            None => None,
        };
        let read = match &stored {
            Some(stored) => stored.read(call).await,
            None => Ok(Some(Material::default())),
        };
        let (mut kept, is_broken, unread) = match read {
            Ok(Some(kept)) => (kept, false, None),
            Ok(None) => (Material::default(), true, None),
            Err(failure) => (Material::default(), false, Some(failure)),
        };
        let config = self.config(&existing, &kept).await?;
        let settings = &config.settings;
        let next = settings.endpoint();
        let changes_address = existing.endpoint.as_deref().map(spelled) != next.map(spelled);
        if let Some(next) = next.filter(|next| changes_address && !next.is_empty()) {
            check(call, Some(next)).await?;
            if existing.organization.is_none() {
                assert_unshared(db, actor, next, Some(&existing.id)).await?;
            }
        }
        if settings.command().is_some() {
            check_command(call)?;
            check(call, settings.authorization_server()).await?;
        } else if existing.is_local() {
            check_command_admin(call).await?;
        }
        if !kept.fields.get("args").is_some_and(|args| !args.is_null()) {
            kept.fields.insert("args".into(), json!(existing.args));
        }
        let changes_command = existing.command.as_deref() != settings.command();
        let mut update = settings.update(&kept, changes_address, changes_command);
        // Credentials that are broken must not stay with a new address.
        if is_broken && changes_address && update == Update::Keep {
            update = Update::Store(Material::default());
        }
        let now = Now {
            transport: &existing.transport,
            command: existing.command.as_deref(),
        };
        let is_moved = settings.moves(&now, &kept, &update, changes_address);
        // Without the credentials, a move or other ones would lose what they keep.
        if let Some(unread) = unread
            && (changes_address || update != Update::Keep)
            && !settings.clears
        {
            return Err(unread.into());
        }
        let next = match &update {
            Update::Store(material) => {
                if settings.command().is_some() {
                    self.check_command(call, material).await?;
                }
                Some(material).filter(|material| **material != Material::default())
            }
            Update::Keep => None,
        };
        let moves = moves::plan(call, &existing, settings, changes_address).await?;
        let next = match next {
            Some(material) => Some(Sealed::new(call, material).await?),
            None => None,
        };
        Ok(Prepared {
            existing,
            stored,
            config,
            update,
            is_moved,
            changes_address,
            moves,
            next,
        })
    }

    async fn check_command(&self, call: &Call, material: &Material) -> Result<(), Error> {
        let client = material.client();
        let server = client.and_then(|client| text(client, "authorization_server"));
        check(call, server).await?;
        let (none, fields) = (Fields::new(), &material.fields);
        let env = object(fields, "env").unwrap_or(&none);
        let files = object(fields, "files").unwrap_or(&none);
        check_references(env, files, client.is_some())
    }

    /// Writes it, unless the server or its credentials changed since it was prepared.
    async fn write(
        &self,
        call: &Call,
        organization: Option<&str>,
        prepared: &Prepared,
    ) -> Result<Option<Saved>, Error> {
        let actor = &call.actor;
        let Prepared {
            existing,
            stored,
            config,
            update,
            ..
        } = prepared;
        let (settings, moves) = (&config.settings, prepared.moves.as_deref());
        let clears = *update != Update::Keep && prepared.next.is_none();
        let replaces = prepared.next.is_some() || clears;
        let tx = call.db.begin(locking()).await?;
        self.lock(call, &tx, prepared).await?;
        let current = Server::changeable(&tx, actor, self.id, organization).await?;
        let current = current.ok_or(Error::Missing)?;
        if prepared.is_moved || prepared.next.is_some() {
            permits::assert_organization(&tx, actor, &current.permit()).await?;
        }
        if current.revision != existing.revision
            || current.secret != existing.secret
            || current.endpoint != existing.endpoint
        {
            return Ok(None);
        }
        let secret = match &current.secret {
            Some(secret) => locked(&tx, actor, secret).await?,
            None => None,
        };
        if secret.as_ref() != stored.as_ref().map(|stored| &stored.text) {
            return Ok(None);
        }
        let moved = moves::apply(&tx, actor, self.id, settings, moves).await?;
        let Some(moved) = moved else {
            return Ok(None);
        };
        // The names of an organization's servers are kept apart by an index of their own.
        if config.slug != current.slug
            && let Some(home) = &current.space
        {
            let (all, further) = (current.all_spaces, current.further.clone());
            let placed = Availability::new(Some(home), all, further);
            let slug = &config.slug;
            require_free_name(&tx, actor, Named::Server, slug, self.id, &placed).await?;
        }
        if let Some(next) = &prepared.next {
            next.insert(&tx, &Owner::of(&current, actor)).await?;
        }
        let columns = self.columns(prepared, &current, replaces);
        let sql = format!(
            r#"UPDATE "mcp_servers" SET "revision" = "revision" + 1, {} WHERE "id" = $1"#,
            columns.assigned(2)
        );
        let params: Vec<&dyn Param> = std::iter::once(&self.id as &dyn Param)
            .chain(columns.params())
            .collect();
        tx.execute(&sql, &params).await?;
        // A card's chat is taken after the server, as adding an account and removing one do.
        if let Some(card) = self.card() {
            let address = settings.endpoint();
            app_card::check(call, &tx, card, Some(self.id), address).await?;
        }
        if let Some(stored) = stored.as_ref().filter(|_| replaces) {
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1"#;
            tx.execute(sql, &[&stored.id]).await?;
        }
        let chosen = self.access.as_ref().filter(|access| !access.all_bots);
        let events = match chosen.filter(|_| current.organization.is_none()) {
            Some(access) => choose(call, &tx, self.id, &access.bots).await?,
            // Where all of them use it their choice stays as it was, for when only some do again.
            None => Vec::new(),
        };
        let server = Server::all(&tx, r#"item."id" = $1"#, &[&self.id]).await?;
        let mut server = server.into_iter().next().ok_or(Error::Missing)?;
        server.further.clear();
        tx.commit().await?;
        Ok(Some(Saved {
            server,
            events,
            moved,
        }))
    }

    fn card(&self) -> Option<&Card> {
        match &self.edit {
            Edit::Settings { card, .. } => card.as_ref(),
            Edit::Secret(_) => None,
        }
    }

    /// Takes everything that the save changes, in the order in which others do: names, addresses,
    /// policies, the bots' servers, and then the servers themselves.
    async fn lock(&self, call: &Call, tx: &Transaction, prepared: &Prepared) -> Result<(), Error> {
        let actor = &call.actor;
        let (existing, config) = (&prepared.existing, &prepared.config);
        if config.slug != existing.slug && existing.organization.is_none() {
            lock(tx, &format!("names:mcpServer:{}", actor.user_id)).await?;
        }
        let next = config.settings.endpoint();
        if let Some(next) = next.filter(|next| prepared.changes_address && !next.is_empty())
            && let Some(organization) = &existing.organization
        {
            lock(tx, &format!("mcp-endpoints:{organization}")).await?;
            assert_unshared(tx, actor, next, Some(&existing.id)).await?;
        }
        let moves = prepared.moves.as_deref();
        if prepared.is_moved {
            let keys = moves::keys(existing, moves);
            permits::assert_owns_spaces_allowing(tx, &actor.user_id, &keys).await?;
        }
        if self.card().is_some() {
            Policy::held(tx, &actor.space_id).await?;
            permits::assert_server(tx, actor, &existing.permit()).await?;
        }
        if self.access.as_ref().is_some_and(|access| !access.all_bots) {
            lock_assignments(tx, actor).await?;
        }
        moves::hold(tx, actor, self.id, moves).await
    }

    fn columns(&self, prepared: &Prepared, current: &Server, replaces: bool) -> Columns {
        let Prepared { config, update, .. } = prepared;
        let settings = &config.settings;
        let none = Fields::new();
        let kept = |name: &str| match update {
            Update::Store(material) => Some(object(&material.fields, name).unwrap_or(&none)),
            Update::Keep => None,
        };
        let headers = match (&settings.reached, kept("headers")) {
            (Reached::With { .. }, _) => names(&none),
            // What is stored can lack headers that were sent.
            (Reached::At { .. }, Some(kept)) => names(kept),
            (Reached::At { headers, .. }, None) if prepared.changes_address => {
                let given = headers.iter().filter(|(_, value)| is_given(Some(value)));
                let given = given.map(|(name, value)| (name.clone(), value.clone()));
                names(&given.collect())
            }
            (Reached::At { headers, .. }, None) => names(headers),
        };
        let has_args = match update {
            Update::Store(material) => material.fields.get("args"),
            Update::Keep => None,
        };
        let has_args = has_args.and_then(|args| args.as_array());
        let mut columns = Columns::default();
        columns.set("slug", config.slug.clone());
        columns.set("name", stored_name(&config.name).into_owned());
        columns.set("description", config.description.clone());
        columns.set("transport", settings.transport());
        columns.set("endpoint", settings.endpoint().map(str::to_owned));
        columns.set("command", settings.command().map(str::to_owned));
        columns.set("args", json!([]));
        columns.set("hasArgs", has_args.is_some_and(|args| !args.is_empty()));
        columns.set("env", names(&settings.given().0));
        columns.set_given("files", kept("files").map(names));
        columns.set("headers", headers);
        columns.set("enabled", config.enabled);
        columns.set_given("verbatimResults", config.verbatim);
        // An organization's server is for every bot.
        let access = self.access.as_ref();
        let access = access.filter(|_| current.organization.is_none());
        columns.set_given("allBots", access.map(|access| access.all_bots));
        // What was seen of it was of the settings before.
        columns.set("healthStatus", "unknown");
        columns.set("healthMessage", None::<String>);
        columns.set("healthToolCount", None::<i32>);
        columns.set("healthCheckedAt", None::<Timestamp>);
        if replaces {
            let next = prepared.next.as_ref().map(|next| next.id.clone());
            columns.set("secretId", next);
        }
        columns.set("updatedAt", Timestamp::now());
        columns
    }
}

/// Saves it, and begins to ask the server and the accounts that moved with it what they can do.
pub async fn save(call: &Call, asked: &Asked<'_>) -> Result<Value, Error> {
    let organization = managed(&call.db, &call.actor).await?;
    let organization = organization.as_deref();
    for _ in 0..ATTEMPTS {
        let prepared = asked.prepare(call, organization).await?;
        let written = Box::pin(asked.write(call, organization, &prepared)).await;
        let saved = written.map_err(|error| match error.is_unique_violation() {
            true => name_taken(),
            false => error,
        })?;
        let Some(saved) = saved else {
            continue;
        };
        tell(call, &saved.events);
        moves::check(call, saved.moved).await;
        let sign_in = SignIn::of_server(call, &saved.server).await?.into();
        // It is saved already, so that a check which does not begin fails nothing.
        let begin = probe::begin(call, saved.server.clone(), &sign_in);
        let begin = async { begin.await.map_err(Error::into_failure) };
        let log = &call.services.log;
        let shown: Option<Server> = log.best_effort("probe a saved MCP server", begin).await;
        let server = shown.unwrap_or(saved.server);
        return Ok(server.shown(call, &sign_in, organization).into());
    }
    Err(conflict("MCP credentials changed; retry"))
}
