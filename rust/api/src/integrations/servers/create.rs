//! Adds tool servers. Mirrors `createMcpServer` in `apps/api/src/routes/mcp.ts`, and
//! `prepareMcpServer` and `insertMcpServer` in `apps/api/src/integrations/mcp-servers.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_mcp::oauth::material::Fields;
use rakazo_mcp::settings::{Client, Reached, Settings, wrong_references};
use serde_json::{Map, Value as Json};
use url::Url;

use super::address::{check, check_command};
use super::assignments::choose;
use super::kept::{Owner, Sealed};
use super::sign_in::SignIn;
use super::{Server, probe};
use crate::auth::session::Actor;
use crate::availability::{Availability, Kind as Named, require_free_name};
use crate::integrations::permits::{self, Own};
use crate::integrations::server_shared_in;
use crate::organizations::{admin_required, lock, managed};
use crate::routes::availability::not_found;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::is_in_all;

/// What a member enters for a server.
#[derive(Clone)]
pub struct Config {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub verbatim: Option<bool>,
    pub settings: Settings,
}

impl Config {
    pub fn read(entered: &Value) -> Self {
        let fields = match Json::from(entered.clone()) {
            Json::Object(fields) => fields,
            _ => Map::new(),
        };
        Self {
            slug: given(entered, "slug").to_owned(),
            name: given(entered, "name").to_owned(),
            description: given(entered, "description").to_owned(),
            enabled: entered.at("enabled").is_truthy(),
            verbatim: match entered.at("verbatimResults") {
                Value::Bool(verbatim) => Some(*verbatim),
                _ => None,
            },
            settings: Settings::read(&fields),
        }
    }
}

/// Only the names, as the values are sealed.
pub fn names(fields: &Fields) -> Json {
    let names = fields.keys().map(|name| (name.clone(), Json::Bool(true)));
    names.collect::<Map<_, _>>().into()
}

pub fn name_taken() -> Error {
    let message = "An MCP server with that name already exists.";
    ClientError::new(Kind::Conflict, message).into()
}

/// The same address in the one spelling, also of one that is none.
pub fn spelled(address: &str) -> String {
    Url::parse(address).map_or_else(|_| address.to_owned(), String::from)
}

/// Refuses another server at an address where the organization shares one with the member here.
pub async fn assert_unshared(
    db: &impl Queries,
    actor: &Actor,
    address: &str,
    except: Option<&str>,
) -> Result<(), Error> {
    let sql = format!(
        r#"SELECT item."endpoint" FROM "mcp_servers" AS item
        WHERE {} AND item."endpoint" IS NOT NULL AND item."id" IS DISTINCT FROM $3"#,
        server_shared_in("item")
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &except];
    let address = spelled(address);
    for row in db.rows(&sql, &params).await? {
        if spelled(row.try_get(0)?) == address {
            let message = "Your organization already added this MCP server.";
            let error = ClientError::new(Kind::Conflict, message);
            return Err(error.with_code("MCP_SERVER_IN_ORGANIZATION").into());
        }
    }
    Ok(())
}

/// Checks where the server leads, and seals its credentials.
pub async fn prepare(call: &Call, settings: &Settings) -> Result<Option<Sealed>, Error> {
    check(call, settings.endpoint()).await?;
    if settings.command().is_some() {
        check_command(call)?;
        let (env, files) = settings.given();
        let has_client = matches!(settings.client, Client::Given(_));
        check_references(&env, &files, has_client)?;
        check(call, settings.authorization_server()).await?;
    }
    match settings.material() {
        Some(material) => Sealed::new(call, &material).await.map(Some),
        None => Ok(None),
    }
}

pub fn check_references(env: &Fields, files: &Fields, has_client: bool) -> Result<(), Error> {
    match wrong_references(env, files, has_client) {
        Some(message) => Err(ClientError::new(Kind::BadRequest, message).into()),
        None => Ok(()),
    }
}

/// Whose a new server is.
pub enum Place<'a> {
    Organization(&'a str),
    /// The member's own, in these of their Spaces.
    Member(Availability),
    /// One that came with a bot, in this Space only. It may be at an address where the organization
    /// has one too.
    Bot,
}

pub struct New<'a> {
    pub config: &'a Config,
    pub sealed: Option<&'a Sealed>,
    pub place: Place<'a>,
    pub all_bots: bool,
    /// The server that this is a further account of.
    pub account_of: Option<&'a str>,
}

impl New<'_> {
    pub async fn insert(&self, call: &Call, tx: &Transaction) -> Result<Server, Error> {
        let (actor, config) = (&call.actor, self.config);
        let endpoint = config.settings.endpoint();
        let organization = match &self.place {
            Place::Organization(id) => Some(*id),
            Place::Member(_) | Place::Bot => None,
        };
        if organization.is_none() {
            permits::assert_personal(tx, &actor.space_id, Own::Server).await?;
        }
        if let Some(endpoint) = endpoint.filter(|_| !matches!(self.place, Place::Bot)) {
            assert_unshared(tx, actor, endpoint, None).await?;
        }
        let (owner, all_spaces, further) = match &self.place {
            Place::Organization(id) => (Owner::organization(id), false, Vec::new()),
            Place::Bot => (Owner::member(actor, false), false, Vec::new()),
            Place::Member(wanted) => {
                require_free_name(tx, actor, Named::Server, &config.slug, "", wanted).await?;
                let is_shared = wanted.all_spaces || wanted.spaces.len() > 1;
                let further = wanted.spaces.iter();
                let further = further.filter(|space| **space != actor.space_id);
                let further = further.cloned().collect();
                (Owner::member(actor, is_shared), wanted.all_spaces, further)
            }
        };
        if let Some(sealed) = self.sealed {
            sealed.insert(tx, &owner).await?;
        }
        let (env, files) = config.settings.given();
        let headers = match &config.settings.reached {
            Reached::At { headers, .. } => names(headers),
            Reached::With { .. } => names(&Fields::new()),
        };
        let of_member = organization.is_none();
        let (id, now) = (row_id::create()?, Timestamp::now());
        let sql = r#"INSERT INTO "mcp_servers" ("id", "organizationId", "spaceId", "userId", "allSpaces", "allBots",
                "slug", "name", "description", "transport", "endpoint", "command", "hasArgs", "env", "files", "headers",
                "secretId", "accountOfId", "enabled", "verbatimResults", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $21)"#;
        let params: [&dyn Param; 21] = [
            &id,
            &organization,
            &of_member.then_some(&*actor.space_id),
            &of_member.then_some(&*actor.user_id),
            &all_spaces,
            &(self.all_bots || organization.is_some()),
            &config.slug,
            &Name(&config.name),
            &config.description,
            &config.settings.transport(),
            &endpoint,
            &config.settings.command(),
            &config.settings.has_args(),
            &names(&env),
            &names(&files),
            &headers,
            &self.sealed.map(|sealed| &*sealed.id),
            &self.account_of,
            &config.enabled,
            &config.verbatim.unwrap_or(false),
            &now,
        ];
        tx.execute(sql, &params).await?;
        if !further.is_empty() {
            let sql = r#"INSERT INTO "mcp_server_spaces" ("serverId", "spaceId", "userId")
                SELECT $1, "space", $3 FROM unnest($2::text[]) AS "space""#;
            tx.execute(sql, &[&id, &further, &actor.user_id]).await?;
        }
        let server = Server::all(tx, r#"item."id" = $1"#, &[&id]).await?.pop();
        let mut server = server.ok_or(Error::Missing)?;
        server.further = further;
        Ok(server)
    }
}

/// Tells who shows the servers of this Space, or of all of an organization's, that they changed.
pub fn tell_changed(call: &Call, organization: Option<&str>) {
    let signals = &call.services.signals;
    match organization {
        Some(organization) => signals.organization_capabilities_changed(organization),
        None => signals.space_changed(&call.actor.space_id, "capabilities"),
    }
}

/// Begins to ask a new server what it can do, and shows it.
pub async fn announce(call: &Call, server: Server) -> Result<Value, Error> {
    let sign_in = SignIn::of_server(call, &server).await?.into();
    let server = probe::begin(call, server, &sign_in).await?;
    let organization = managed(&call.db, &call.actor).await?;
    let shown = server.shown(call, &sign_in, organization.as_deref());
    Ok(shown.into())
}

/// Who gets a new server.
#[derive(Default)]
pub struct Whose {
    /// Only these of the member's Spaces, in place of all.
    pub spaces: Option<Vec<String>>,
    /// Only these of the member's bots, in place of all.
    pub bots: Option<Vec<String>>,
    /// Every member of the organization, whose admins add it.
    pub is_shared: bool,
}

/// Refuses who may add nothing here. Answers the organization that gets it.
pub async fn owner(call: &Call, is_shared: bool) -> Result<Option<String>, Error> {
    let (db, actor) = (&call.db, &call.actor);
    if !is_shared {
        permits::assert_personal(db, &actor.space_id, Own::Server).await?;
    }
    permits::assert_tool(db, actor, &[]).await?;
    match is_shared {
        true => Ok(Some(managed(db, actor).await?.ok_or_else(admin_required)?)),
        false => Ok(None),
    }
}

/// Where what a member adds by hand is available: in all of their Spaces.
pub fn everywhere(actor: &Actor) -> Availability {
    Availability::new(Some(&actor.space_id), true, Vec::new())
}

/// Adds a server that came with a bot, and lets the Space use it.
pub async fn bring(
    call: &Call,
    tx: &Transaction,
    config: &Config,
    sealed: Option<&Sealed>,
) -> Result<Server, Error> {
    let new = New {
        config,
        sealed,
        place: Place::Bot,
        all_bots: false,
        account_of: None,
    };
    let server = new.insert(call, tx).await?;
    permits::allow(tx, &call.actor, &call.caller, &server.permit().keys()).await?;
    Ok(server)
}

pub async fn create(call: &Call, config: &Config, whose: &Whose) -> Result<Value, Error> {
    let organization = owner(call, whose.is_shared).await?;
    let organization = organization.as_deref();
    let sealed = prepare(call, &config.settings).await?;
    let made = insert(call, config, sealed.as_ref(), organization, whose).await;
    let server = made.map_err(|error| match error.is_unique_violation() {
        // The short name comes from the name, so that this is a second one with the same name.
        true => name_taken(),
        false => error,
    })?;
    tell_changed(call, organization);
    announce(call, server).await
}

async fn insert(
    call: &Call,
    config: &Config,
    sealed: Option<&Sealed>,
    organization: Option<&str>,
    whose: &Whose,
) -> Result<Server, Error> {
    let actor = &call.actor;
    let tx = call.db.begin(Options::default()).await?;
    if let Some(organization) = organization {
        lock(&tx, &format!("mcp-endpoints:{organization}")).await?;
    }
    if let Some(spaces) = &whose.spaces {
        if !spaces.contains(&actor.space_id) {
            let message = "Include the current space.";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        if !is_in_all(&tx, actor, spaces).await? {
            return Err(not_found());
        }
    }
    let new = New {
        config,
        sealed,
        place: match (organization, &whose.spaces) {
            (Some(organization), _) => Place::Organization(organization),
            (None, Some(spaces)) => Place::Member(Availability {
                all_spaces: false,
                spaces: spaces.clone(),
            }),
            (None, None) => Place::Member(everywhere(actor)),
        },
        all_bots: whose.bots.is_none(),
        account_of: None,
    };
    let server = new.insert(call, &tx).await?;
    permits::allow(&tx, actor, &call.caller, &server.permit().keys()).await?;
    if let Some(bots) = &whose.bots {
        choose(call, &tx, &server.id, bots).await?;
    }
    tx.commit().await?;
    Ok(server)
}
