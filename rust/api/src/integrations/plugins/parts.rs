//! Adds and removes the connector or the skills of an installed plugin. Mirrors `setPluginParts` in
//! `apps/api/src/integrations/plugin-installs.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::{Queries, retry_conflicts};
use rakazo_db::value::Param;
use serde_json::{Map, Value as Json};

use super::Loaded;
use super::install::{
    confirmed, conflict, hold, hold_servers, is_managed, remembered, tell_changed,
};
use super::rows::{
    Part, Place, Prepared, add_servers, add_skills, assert_allowed, assert_names_free, at_length,
    name_taken, prepare,
};
use crate::integrations::capabilities::{self, COLUMNS, CONFIG, remove_servers, shown};
use crate::integrations::install_in;
use crate::integrations::own_install;
use crate::integrations::permits;
use crate::integrations::servers::cards::{Told, tell};
use crate::organizations::require_managed;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::policy::tool_key;

fn not_installed() -> Error {
    Refused::new("NOT_FOUND", 404, "Plugin is not installed").into()
}

/// An install as it was before the change.
struct Installed {
    place: Place,
    source: String,
    version: String,
    digest: String,
    config: Map<String, Json>,
}

impl Installed {
    const COLUMNS: &str = r#"item."id", item."organizationId", item."spaceId", item."userId", item."allSpaces",
        ARRAY(SELECT placed."spaceId" FROM "capability_install_spaces" AS placed WHERE placed."installId" = item."id"
            AND placed."spaceId" IS DISTINCT FROM item."spaceId" ORDER BY placed."spaceId"),
        item."source", COALESCE(item."version", ''), COALESCE(item."digest", ''), item."config""#;

    /// What a change is planned from has to be readable, as it is written back.
    fn of(call: &Call, row: &Row) -> Result<Self, Error> {
        let install: String = row.try_get(0)?;
        let config: Json = row.try_get(9)?;
        let config = CONFIG.required(&call.services, &install, &config.into())?;
        Ok(Self {
            place: Place {
                install,
                organization: row.try_get(1)?,
                space: row.try_get(2)?,
                user: row.try_get(3)?,
                all_spaces: row.try_get(4)?,
                further: row.try_get(5)?,
            },
            source: row.try_get(6)?,
            version: row.try_get(7)?,
            digest: row.try_get(8)?,
            config: match Json::from(config) {
                Json::Object(config) => config,
                _ => Map::new(),
            },
        })
    }

    /// The parts it has. Those from before one could choose have all.
    fn parts(&self) -> Vec<Part> {
        let parts = self.config.get("parts").and_then(Part::list);
        parts.unwrap_or_else(|| Part::ALL.to_vec())
    }

    /// The commit it was installed from, so that another part is of the same content.
    fn pinned(&self) -> String {
        let mut place = self.source.split('#');
        let repository = place.next().unwrap_or_default();
        let folder = place.next().filter(|folder| !folder.is_empty());
        let folder = folder.map(|folder| format!("#{folder}"));
        format!(
            "{repository}@{}{}",
            self.version,
            folder.unwrap_or_default()
        )
    }
}

/// What becomes of the parts.
struct Change<'a> {
    before: &'a [Part],
    adding: &'a [Part],
    added: &'a [Part],
    removing: &'a [Part],
    /// The parts afterwards.
    parts: &'a [Part],
    loaded: Option<&'a Loaded>,
}

async fn write(
    call: &Call,
    known: &Installed,
    change: &Change<'_>,
    prepared: &[Prepared<'_>],
) -> Result<(Value, Vec<Told>), Error> {
    let actor = &call.actor;
    let organization = known.place.organization.as_deref();
    let tx = call.db.begin(at_length()).await?;
    hold(&tx, call, organization).await?;
    if !change.adding.is_empty() {
        assert_allowed(&tx, call, organization, change.added).await?;
    }
    hold_servers(&tx, organization, prepared).await?;
    let managed = match organization {
        Some(_) => Some(require_managed(&tx, actor).await?),
        None => None,
    };
    let sql = format!(
        r#"SELECT {} FROM "capability_installs" AS item
        WHERE item."id" = $3 AND ({} OR item."organizationId" = $4)"#,
        Installed::COLUMNS,
        own_install("item")
    );
    let id = &known.place.install;
    let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, id, &managed];
    let row = tx.first(&sql, &params).await?.ok_or_else(not_installed)?;
    if !prepared.is_empty() {
        // A Space that allows the plugin allows its servers, so that an owner of each has to agree.
        let keys = [tool_key("capability", id)];
        permits::allow(&tx, actor, &call.caller, &keys).await?;
        permits::assert_owns_spaces_allowing(&tx, &actor.user_id, &keys).await?;
    }
    let Installed {
        place, mut config, ..
    } = {
        let now = Installed::of(call, &row)?;
        // The change was planned from what nobody held.
        let parts = now.parts();
        let is_same = parts.len() == change.before.len()
            && parts.iter().all(|part| change.before.contains(part));
        if !is_same {
            return Err(conflict("Plugin changed. Reload and try again"));
        }
        now
    };
    let skills = change
        .loaded
        .filter(|_| change.added.contains(&Part::Skills));
    if let Some(loaded) = skills {
        assert_names_free(call, &tx, &loaded.plugin, &place).await?;
    }
    let mut told = Vec::new();
    if change.removing.contains(&Part::Connector) {
        told = remove_servers(call, &tx, id).await?;
    }
    if change.removing.contains(&Part::Skills) {
        let sql = r#"DELETE FROM "agent_skills" WHERE "installId" = $1"#;
        tx.execute(sql, &[id]).await?;
    }
    if let Some(loaded) = skills {
        add_skills(&tx, &loaded.plugin, &place).await?;
    }
    if let Some(loaded) = change.loaded {
        add_servers(call, &tx, &loaded.plugin, &place, prepared).await?;
        let kept = config.get("mcpServers").filter(|_| prepared.is_empty());
        let kept = kept.filter(|kept| !kept.is_null()).cloned();
        config.extend(remembered(loaded, prepared));
        // Servers that were there already keep what was found out about signing in to them.
        config.extend(kept.map(|kept| ("mcpServers".to_owned(), kept)));
    }
    config.insert("parts".into(), Part::names(change.parts));
    let sql = format!(
        r#"UPDATE "capability_installs" AS item SET "config" = $2 WHERE item."id" = $1 RETURNING {COLUMNS}"#
    );
    let row = tx.first(&sql, &[id, &Json::Object(config)]).await?;
    tx.commit().await?;
    let install = shown(call, &row.ok_or(Error::Missing)?, organization)?;
    Ok((install, told))
}

/// Changes the parts, and answers the install, or nothing where no part is left.
async fn change(
    call: &Call,
    id: &str,
    wanted: &[Part],
) -> Result<Option<(Value, Vec<Told>, Option<String>)>, Error> {
    let sql = format!(
        r#"SELECT {} FROM "capability_installs" AS item WHERE item."id" = $3 AND item."kind" = 'plugin' AND {}"#,
        Installed::COLUMNS,
        install_in("item")
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &call.actor.user_id, &id];
    let row = call
        .db
        .first(&sql, &params)
        .await?
        .ok_or_else(not_installed)?;
    let organization: Option<String> = row.try_get(1)?;
    let is_whole = !row.try_get::<_, &str>(7)?.is_empty() && !row.try_get::<_, &str>(8)?.is_empty();
    if !is_whole || !is_managed(call, organization.as_deref()).await? {
        return Err(not_installed());
    }
    if wanted.is_empty() {
        return Ok(None);
    }
    let known = Installed::of(call, &row)?;
    let organization = organization.as_deref();
    let before = known.parts();
    let not_in = |parts: &[Part], others: &[Part]| {
        let parts = parts.iter().filter(|part| !others.contains(part));
        parts.copied().collect::<Vec<_>>()
    };
    let (adding, removing) = (not_in(wanted, &before), not_in(&before, wanted));
    // Parts can still be removed where they are not allowed any more.
    let loaded = match adding.is_empty() {
        true => None,
        false => {
            assert_allowed(&call.db, call, organization, &adding).await?;
            Some(confirmed(call, &known.pinned(), &known.digest).await?)
        }
    };
    let added = loaded
        .as_ref()
        .map(|loaded| Part::of(&loaded.plugin, &adding));
    let added = added.unwrap_or_default();
    let parts = [not_in(&before, &removing), added.clone()].concat();
    if parts.is_empty() {
        return Ok(None);
    }
    let servers = loaded.as_ref().filter(|_| added.contains(&Part::Connector));
    let servers = servers.map_or(&[][..], |loaded| &loaded.plugin.servers);
    let prepared = prepare(call, servers).await?;
    let change = Change {
        before: &before,
        adding: &adding,
        added: &added,
        removing: &removing,
        parts: &parts,
        loaded: loaded.as_ref(),
    };
    let written = retry_conflicts(async || write(call, &known, &change, &prepared).await).await;
    let (install, told) = written.map_err(|error| match error.is_unique_violation() {
        true => name_taken(),
        false => error,
    })?;
    Ok(Some((install, told, organization.map(str::to_owned))))
}

pub async fn set(call: &Call, id: &str, wanted: &[Part]) -> Result<Value, Error> {
    let install = match change(call, id, wanted).await? {
        Some((install, told, organization)) => {
            tell_changed(call, organization.as_deref());
            tell(call, &told);
            install
        }
        None => {
            capabilities::remove(call, id).await?;
            Value::Null
        }
    };
    Ok(Object::from_iter([("install", install)]).into())
}
