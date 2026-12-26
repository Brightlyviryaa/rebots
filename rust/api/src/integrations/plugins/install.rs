//! Installs a plugin that somebody previewed. Mirrors `installPlugin` in
//! `apps/api/src/integrations/plugin-installs.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_mcp::oauth::exchange::Needs;
use serde_json::{Map, Value as Json};

use super::rows::{
    Part, Place, Prepared, add_servers, add_skills, assert_allowed, assert_names_free, at_length,
    prepare,
};
use super::told::told;
use super::{Loaded, load, not_loaded};
use crate::integrations::capabilities::{COLUMNS, shown};
use crate::integrations::permits;
use crate::organizations::{lock, managed, require_managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::policy::tool_key;

pub fn refused(message: &str) -> Error {
    Refused::new("BAD_REQUEST", 400, message).into()
}

pub fn conflict(message: &str) -> Error {
    Refused::new("CONFLICT", 409, message).into()
}

/// Reads the plugin again. One that is not the same as what was shown is refused.
pub async fn confirmed(call: &Call, address: &str, digest: &str) -> Result<Loaded, Error> {
    let loaded = load(call, address, false).await.map_err(|failure| {
        not_loaded(call, &failure);
        let otherwise = "Could not load a supported plugin from this repository";
        ClientError::new(Kind::BadRequest, told(&failure, otherwise))
    })?;
    let plugin = &loaded.plugin;
    if plugin.digest != digest && plugin.old_digest.as_deref() != Some(digest) {
        let message = "Plugin content changed; preview and confirm again";
        return Err(conflict(message));
    }
    Ok(loaded)
}

/// What an install remembers of its plugin.
pub fn remembered(loaded: &Loaded, prepared: &[Prepared<'_>]) -> Map<String, Json> {
    let needs: Vec<Needs> = prepared.iter().map(|one| one.needs.clone()).collect();
    match Json::from(loaded.plugin.shown(&needs)) {
        Json::Object(fields) => fields,
        _ => Map::new(),
    }
}

/// Keeps others from changing the plugins of this owner until the transaction ends.
pub async fn hold(tx: &Transaction, call: &Call, organization: Option<&str>) -> Result<(), Error> {
    let owner = organization.unwrap_or(&call.actor.user_id);
    lock(tx, &format!("plugin:{owner}")).await
}

/// Holds an organization's servers, before the Space's policy, as everyone who adds one does.
pub async fn hold_servers(
    tx: &Transaction,
    organization: Option<&str>,
    prepared: &[Prepared<'_>],
) -> Result<(), Error> {
    match organization.filter(|_| !prepared.is_empty()) {
        Some(organization) => lock(tx, &format!("mcp-endpoints:{organization}")).await,
        None => Ok(()),
    }
}

/// What was asked for.
struct Wanted<'a> {
    name: &'a str,
    organization: Option<&'a str>,
    parts: &'a [Part],
}

async fn write(
    call: &Call,
    loaded: &Loaded,
    wanted: &Wanted<'_>,
    prepared: &[Prepared<'_>],
) -> Result<Value, Error> {
    let (actor, plugin) = (&call.actor, &loaded.plugin);
    let Wanted {
        name,
        organization,
        parts,
    } = *wanted;
    let tx = call.db.begin(at_length()).await?;
    hold(&tx, call, organization).await?;
    assert_allowed(&tx, call, organization, parts).await?;
    hold_servers(&tx, organization, prepared).await?;
    if organization.is_some()
        && require_managed(&tx, actor).await?.as_str() != organization.unwrap_or_default()
    {
        let message = "Organization access changed.";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    // It is available in all of the member's Spaces, so that one install is enough.
    let system = tx.elevate("owner's plugin installs across their spaces");
    let system = system.await?;
    let sql = r#"SELECT 1 FROM "capability_installs" WHERE "kind" = 'plugin' AND "source" = $1
        AND CASE WHEN $2::text IS NULL THEN "userId" = $3 ELSE "organizationId" = $2 END LIMIT 1"#;
    let address = loaded.address();
    let params: [&dyn Param; 3] = [&address, &organization, &actor.user_id];
    let installed = tx.first(sql, &params).await?.is_some();
    system.restore().await?;
    if installed {
        return Err(conflict("This plugin is already installed"));
    }
    let own = organization.is_none();
    let place = Place {
        install: row_id::create()?,
        organization: organization.map(str::to_owned),
        space: own.then(|| actor.space_id.clone()),
        user: own.then(|| actor.user_id.clone()),
        all_spaces: own,
        further: Vec::new(),
    };
    if parts.contains(&Part::Skills) {
        assert_names_free(call, &tx, plugin, &place).await?;
    }
    let mut config = remembered(loaded, prepared);
    let source = &loaded.source;
    config.insert("requestedRef".into(), source.reference.clone().into());
    config.insert("subdir".into(), source.folder.clone().into());
    config.insert("parts".into(), Part::names(parts));
    let name = Some(trim(name)).filter(|name| !name.is_empty());
    let sql = r#"INSERT INTO "capability_installs" ("id", "organizationId", "spaceId", "userId", "allSpaces", "kind",
            "name", "source", "version", "digest", "config", "createdAt")
        VALUES ($1, $2, $3, $4, $5, 'plugin', $6, $7, $8, $9, $10, $11)"#;
    let params: [&dyn Param; 11] = [
        &place.install,
        &place.organization,
        &place.space,
        &place.user,
        &place.all_spaces,
        &Name(name.unwrap_or(&plugin.name)),
        &address,
        &plugin.commit,
        &plugin.digest,
        &Json::Object(config),
        &Timestamp::now(),
    ];
    tx.execute(sql, &params).await?;
    if !prepared.is_empty() {
        let keys = [tool_key("capability", &place.install)];
        permits::allow(&tx, actor, &call.caller, &keys).await?;
    }
    if parts.contains(&Part::Skills) {
        add_skills(&tx, plugin, &place).await?;
    }
    add_servers(call, &tx, plugin, &place, prepared).await?;
    let sql =
        format!(r#"SELECT {COLUMNS} FROM "capability_installs" AS item WHERE item."id" = $1"#);
    let row = tx.first(&sql, &[&place.install]).await?;
    tx.commit().await?;
    shown(call, &row.ok_or(Error::Missing)?, organization)
}

pub async fn install(call: &Call, input: &Value) -> Result<Value, Error> {
    let has_settings = input
        .at("config")
        .as_object()
        .is_some_and(|it| !it.is_empty());
    if input.at("credential").is_truthy() || has_settings {
        let message = "Plugin credentials must be configured per MCP server after installation";
        return Err(refused(message));
    }
    let digest = input.at("pluginDigest").as_str();
    let Some(digest) = digest.filter(|digest| !digest.is_empty()) else {
        return Err(refused("Preview and confirm the plugin before installing"));
    };
    let organization = match input.at("organization").is_truthy() {
        true => Some(require_managed(&call.db, &call.actor).await?),
        false => None,
    };
    let organization = organization.as_deref();
    let loaded = confirmed(call, given(input, "source"), digest).await?;
    let wanted = Part::list(&input.at("pluginParts").clone().into());
    let parts = Part::of(&loaded.plugin, wanted.as_deref().unwrap_or(&Part::ALL));
    if parts.is_empty() {
        return Err(refused("Plugin has no supported skills or MCP servers"));
    }
    let servers = match parts.contains(&Part::Connector) {
        true => loaded.plugin.servers.as_slice(),
        false => &[],
    };
    assert_allowed(&call.db, call, organization, &parts).await?;
    if !servers.is_empty() {
        permits::assert_tool(&call.db, &call.actor, &[]).await?;
    }
    let prepared = prepare(call, servers).await?;
    let wanted = Wanted {
        name: given(input, "name"),
        organization,
        parts: &parts,
    };
    let written = write(call, &loaded, &wanted, &prepared).await;
    let install = written.map_err(|error| match error.is_unique_violation() {
        true => {
            let message = "Plugin or skill is already installed";
            ClientError::new(Kind::Conflict, message).into()
        }
        false => error,
    })?;
    tell_changed(call, organization);
    Ok(install)
}

/// Tells who shows the installs of this Space, or of all of an organization's.
pub fn tell_changed(call: &Call, organization: Option<&str>) {
    let signals = &call.services.signals;
    match organization {
        Some(organization) => signals.organization_capabilities_changed(organization),
        None => signals.space_changed(&call.actor.space_id, "capabilities"),
    }
}

/// The organization of an install, if the member manages it.
pub async fn is_managed(call: &Call, organization: Option<&str>) -> Result<bool, Error> {
    Ok(match organization {
        Some(owner) => managed(&call.db, &call.actor).await?.as_deref() == Some(owner),
        None => true,
    })
}
