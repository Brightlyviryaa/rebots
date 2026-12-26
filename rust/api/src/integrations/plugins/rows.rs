//! Writes what a plugin adds. Mirrors `addSkills`, `addServerRows` and `withPreparedServers` in
//! `apps/api/src/integrations/plugin-installs.ts`.

use std::time::Duration;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::prefix;
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_mcp::oauth::NO_REGISTRATION;
use rakazo_mcp::oauth::exchange::Needs;
use rakazo_mcp::oauth::material::{Fields, Material};
use serde_json::{Map, Value as Json};

use super::parse::Plugin;
use super::preview::{asked, defaults};
use super::servers::Server;
use crate::availability::{Availability, Kind as Named, require_free_name};
use crate::integrations::permits::{self, Own};
use crate::integrations::servers::address::check;
use crate::integrations::servers::create::assert_unshared;
use crate::integrations::servers::kept::{Owner, Sealed};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Writing all parts of a plugin takes longer than most changes.
pub fn at_length() -> Options {
    Options {
        budget: Duration::from_secs(60),
        ..Options::default()
    }
}

/// The parts of a plugin that can be installed without each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Connector,
    Skills,
}

impl Part {
    pub const ALL: [Self; 2] = [Self::Connector, Self::Skills];

    pub fn name(self) -> &'static str {
        match self {
            Self::Connector => "connector",
            Self::Skills => "skills",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.name() == name)
    }

    /// Those of a list, or nothing where it is no list of parts.
    pub fn list(names: &Json) -> Option<Vec<Self>> {
        let names = names.as_array()?.iter();
        names.map(|name| Self::parse(name.as_str()?)).collect()
    }

    pub fn names(parts: &[Self]) -> Json {
        parts.iter().map(|part| part.name()).collect()
    }

    /// Those of them that the plugin has.
    pub fn of(plugin: &Plugin, wanted: &[Self]) -> Vec<Self> {
        let has = |part: &Self| match part {
            Self::Connector => !plugin.servers.is_empty(),
            Self::Skills => !plugin.skills.is_empty(),
        };
        wanted.iter().copied().filter(has).collect()
    }
}

/// Refuses parts that the organization keeps its members from having of their own.
pub async fn assert_allowed(
    db: &impl Queries,
    call: &Call,
    organization: Option<&str>,
    parts: &[Part],
) -> Result<(), Error> {
    if organization.is_some() {
        return Ok(());
    }
    let own = match parts.contains(&Part::Connector) {
        true => Own::Plugin,
        false => Own::PluginSkills,
    };
    permits::assert_personal(db, &call.actor.space_id, own).await
}

/// A server that was checked before anything is written.
pub struct Prepared<'a> {
    server: &'a Server,
    pub needs: Needs,
    sealed: Option<Sealed>,
}

/// Checks the servers one after the other, and seals what is sent to them.
pub async fn prepare<'a>(call: &Call, servers: &'a [Server]) -> Result<Vec<Prepared<'a>>, Error> {
    let mut prepared = Vec::with_capacity(servers.len());
    let mut clients = None;
    for server in servers {
        check(call, Some(&server.endpoint)).await?;
        let clients = match &clients {
            Some(clients) => clients,
            None => clients.insert(defaults(call, servers).await?),
        };
        let needs = asked(call, server, clients).await;
        let headers = server.headers.iter();
        let headers = headers.map(|(name, value)| (name.clone(), value.as_str().into()));
        let headers = Fields::from_iter(headers);
        let sealed = match headers.is_empty() {
            true => None,
            false => {
                let fields = [("env", Fields::new()), ("headers", headers)];
                let fields = fields.map(|(name, value)| (name.to_owned(), value.into()));
                let material = Material {
                    fields: Fields::from_iter(fields),
                    oauth: None,
                };
                Some(Sealed::new(call, &material).await?)
            }
        };
        prepared.push(Prepared {
            server,
            needs,
            sealed,
        });
    }
    Ok(prepared)
}

/// Where what an install adds is available: wherever the install itself is.
pub struct Place {
    pub install: String,
    pub organization: Option<String>,
    pub space: Option<String>,
    pub user: Option<String>,
    pub all_spaces: bool,
    /// Besides the Space it was installed in.
    pub further: Vec<String>,
}

impl Place {
    /// Adds a row to the further Spaces of an item.
    async fn spread(&self, tx: &Transaction, kind: Named, id: &str) -> Result<(), Error> {
        let Some(user) = self.user.as_ref().filter(|_| !self.further.is_empty()) else {
            return Ok(());
        };
        let (table, column) = kind.placed();
        let sql = format!(
            r#"INSERT INTO {table} ({column}, "spaceId", "userId")
            SELECT $1, "space", $3 FROM unnest($2::text[]) AS "space""#
        );
        tx.execute(&sql, &[&id, &self.further, user]).await?;
        Ok(())
    }
}

/// Refuses skills whose names the member has for others where these would be.
pub async fn assert_names_free(
    call: &Call,
    tx: &Transaction,
    plugin: &Plugin,
    place: &Place,
) -> Result<(), Error> {
    if place.space.is_none() {
        return Ok(());
    }
    let further = place.further.clone();
    let wanted = Availability::new(place.space.as_deref(), place.all_spaces, further);
    for skill in &plugin.skills {
        let free = require_free_name(tx, &call.actor, Named::Skill, &skill.name, "", &wanted);
        free.await.map_err(|error| match error.is_conflict() {
            true => name_taken(),
            false => error,
        })?;
    }
    Ok(())
}

pub fn name_taken() -> Error {
    ClientError::new(Kind::Conflict, "A plugin skill name is already in use").into()
}

/// Parts can be added from another Space that the install is in, and are written to its own one.
/// The caller made sure that the install is the member's or that of the organization they manage.
pub async fn add_skills(tx: &Transaction, plugin: &Plugin, place: &Place) -> Result<(), Error> {
    let reason = "add a plugin's skills where it is installed";
    let system = tx.elevate(reason).await?;
    let sql = r#"INSERT INTO "agent_skills" ("id", "spaceId", "userId", "allSpaces", "organizationId", "name",
            "description", "content", "files", "source", "installId", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'plugin', $10, $11, $11)"#;
    for skill in &plugin.skills {
        let (id, now) = (row_id::create()?, Timestamp::now());
        let files = skill.files.iter();
        let files = files.map(|(path, content)| (path.clone(), Json::from(&**content)));
        let files = (!skill.files.is_empty()).then(|| Json::Object(files.collect()));
        let params: [&dyn Param; 11] = [
            &id,
            &place.space,
            &place.user,
            &place.all_spaces,
            &place.organization,
            &Name(&skill.name),
            &skill.description,
            &&*skill.content,
            &files,
            &place.install,
            &now,
        ];
        tx.execute(sql, &params).await?;
        place.spread(tx, Named::Skill, &id).await?;
    }
    system.restore().await?;
    Ok(())
}

pub async fn add_servers(
    call: &Call,
    tx: &Transaction,
    plugin: &Plugin,
    place: &Place,
    prepared: &[Prepared<'_>],
) -> Result<(), Error> {
    let actor = &call.actor;
    if prepared.is_empty() {
        return Ok(());
    }
    let reason = "add a plugin's connectors where it is installed";
    let system = tx.elevate(reason).await?;
    // A plugin that is in all Spaces can get its connector in one of another organization.
    let home: Option<String> = match place.organization {
        Some(_) => None,
        None => {
            let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1"#;
            let row = tx.first(sql, &[&actor.space_id]).await?;
            row.ok_or(Error::Missing)?.try_get(0)?
        }
    };
    let owner = match &place.organization {
        Some(organization) => Owner::organization(organization),
        None => Owner::member(actor, place.all_spaces || !place.further.is_empty()),
    };
    let sql = r#"INSERT INTO "mcp_servers" ("id", "spaceId", "userId", "allSpaces", "installId",
            "inventoryOrganizationId", "organizationId", "allBots", "slug", "name", "description", "transport",
            "endpoint", "env", "headers", "secretId", "enabled", "healthStatus", "healthMessage", "healthCheckedAt",
            "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, '{}', $14, $15, true,
            COALESCE($16, 'unknown'), $17, $18, $19, $19)"#;
    for (index, one) in prepared.iter().enumerate() {
        let Prepared {
            server,
            needs,
            sealed,
        } = one;
        if place.organization.is_some() {
            assert_unshared(tx, actor, &server.endpoint, None).await?;
        }
        if let Some(sealed) = sealed {
            sealed.insert(tx, &owner).await?;
        }
        let (id, now) = (row_id::create()?, Timestamp::now());
        // The same for every try, short, and no other server's.
        let mark = digest(format!("{}:{index}", place.install));
        let slug = format!("{}-{}", prefix(&plugin.name, 48), prefix(&mark, 12));
        let name = format!("{}: {}", plugin.name, server.name);
        let headers = server.headers.iter();
        let headers = headers.map(|(name, _)| (name.clone(), Json::Bool(true)));
        let lacks_client = needs.client;
        let params: [&dyn Param; 19] = [
            &id,
            &place.space,
            &place.user,
            &place.all_spaces,
            &place.install,
            &home,
            &place.organization,
            &place.organization.is_some(),
            &slug,
            &Name(prefix(&name, 120)),
            &format!("Installed from plugin {}", plugin.name),
            &server.transport,
            &server.endpoint,
            &Json::Object(headers.collect::<Map<_, _>>()),
            &sealed.as_ref().map(|sealed| &*sealed.id),
            &lacks_client.then_some("error"),
            &lacks_client.then_some(NO_REGISTRATION),
            &lacks_client.then_some(now),
            &now,
        ];
        tx.execute(sql, &params).await?;
        place.spread(tx, Named::Server, &id).await?;
    }
    system.restore().await?;
    Ok(())
}
