//! The limits a Space's owner sets for everyone in it. Mirrors `readSpacePolicy` in
//! `packages/db/src/spaces/space-policy.ts` and `apps/api/src/spaces/space-policy.ts`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{parse_json, trim};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::is_owner;
use crate::organizations::{GUEST, live};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

const CONFIG: StoredShape<'static> = StoredShape {
    table: "capability_installs",
    name: "config",
    shape: "",
};

pub struct Policy {
    /// The provider and id of the model every bot runs.
    pub model: Option<(String, String)>,
    pub members_create_bots: bool,
    /// What runs may use; nothing stands for everything.
    pub allowed_tools: Option<Vec<String>>,
}

impl Policy {
    /// A Space without one has none of its limits.
    pub async fn of(db: &impl Queries, space_id: &str) -> Result<Self, Error> {
        let sql = r#"SELECT "modelProvider", "modelId", "membersCreateBots", "restrictTools", "allowedTools"
            FROM "space_policies" WHERE "spaceId" = $1"#;
        let Some(row) = db.first(sql, &[&space_id]).await? else {
            return Ok(Self {
                model: None,
                members_create_bots: true,
                allowed_tools: None,
            });
        };
        let whole = |name: Option<String>| name.filter(|name| !name.is_empty());
        let restricts: bool = row.try_get(3)?;
        let allowed: Vec<String> = row.try_get(4)?;
        Ok(Self {
            model: whole(row.try_get(0)?).zip(whole(row.try_get(1)?)),
            members_create_bots: row.try_get(2)?,
            allowed_tools: restricts.then_some(allowed),
        })
    }

    fn shown(&self) -> Object {
        let model = self.model.as_ref().map(|(provider, model)| {
            let model = [("provider", provider.as_str()), ("modelId", model)];
            model.into_iter().collect::<Object>()
        });
        [
            ("model", Value::from(model)),
            ("membersCreateBots", self.members_create_bots.into()),
            ("allowedTools", self.allowed_tools.clone().into()),
        ]
        .into_iter()
        .collect()
    }
}

/// The tools an owner can allow, each once by its key.
#[derive(Default)]
struct Tools {
    known: HashSet<String>,
    listed: Vec<Value>,
}

impl Tools {
    fn add(&mut self, kind: &str, id: &str, name: &str) {
        let key = match kind {
            "app" => format!("app:{}", trim(id).to_lowercase()),
            _ => format!("{kind}:{id}"),
        };
        if self.known.insert(key.clone()) {
            let tool: Object = [("key", key.as_str()), ("kind", kind), ("name", name)]
                .into_iter()
                .collect();
            self.listed.push(tool.into());
        }
    }
}

/// Whether anyone in the Space `$1` can use the item: their own there, or the organization's `$2`.
fn in_space(spaces: &str, item: &str) -> String {
    format!(
        r#"((item."userId" IN (SELECT "userId" FROM "space_members" WHERE "spaceId" = $1)
            AND (item."spaceId" = $1 OR item."allSpaces" OR EXISTS (SELECT 1 FROM "{spaces}"
                WHERE "{item}" = item."id" AND "spaceId" = $1)))
            OR item."organizationId" = $2)"#
    )
}

/// Whether an install adds tools: one from before parts could be chosen added all it had.
fn connects(call: &Call, id: &str, config: &Value) -> bool {
    if config.as_object().is_none() {
        CONFIG.warn(&call.services, id, MISMATCH, None);
    }
    let known = |part: &Value| matches!(part.as_str(), Some("connector" | "skills"));
    match config.at("parts").as_array() {
        Some(parts) if parts.iter().all(known) => {
            parts.iter().any(|part| part.as_str() == Some("connector"))
        }
        _ => true,
    }
}

/// Every tool in use in the Space, whoever connected it, then the other apps it allows.
async fn tools(call: &Call, allowed: &[String]) -> Result<Vec<Value>, Error> {
    let actor = &call.actor;
    let sql = format!(
        r#"SELECT space."organizationId" FROM "spaces" AS space WHERE space."id" = $1 AND {}
            AND EXISTS (SELECT 1 FROM "member" WHERE "member"."organizationId" = space."organizationId"
                AND "member"."userId" = $2 AND "member"."role" <> $3)"#,
        live(r#"space."organizationId""#)
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
    let row = call.db.first(&sql, &params).await?;
    let organization: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    let reason = "list the tools in use in a Space for its owner's policy";
    let system = call.services.db.system(reason);
    let params: [&dyn Param; 2] = [&actor.space_id, &organization];
    let mut tools = Tools::default();

    // An app's first account carries its plain name; later ones are numbered.
    let sql = r#"SELECT "provider", "displayName" FROM "connections"
        WHERE "status" = 'connected' AND ("spaceId" = $1 OR "organizationId" = $2) ORDER BY "createdAt""#;
    for row in system.rows(sql, &params).await? {
        tools.add("app", row.try_get(0)?, row.try_get(1)?);
    }
    // An install's servers are allowed with it.
    let sql = format!(
        r#"SELECT item."id", item."name" FROM "mcp_servers" AS item
            WHERE item."installId" IS NULL AND {} ORDER BY item."name""#,
        in_space("mcp_server_spaces", "serverId")
    );
    for row in system.rows(&sql, &params).await? {
        tools.add("mcp", row.try_get(0)?, row.try_get(1)?);
    }
    // Skills run whatever the policy says.
    let sql = format!(
        r#"SELECT item."id", item."name", item."kind", item."config"::text FROM "capability_installs" AS item
            WHERE item."kind" <> 'skill' AND {} ORDER BY item."name""#,
        in_space("capability_install_spaces", "installId")
    );
    for row in system.rows(&sql, &params).await? {
        let id: &str = row.try_get(0)?;
        let config: Value = parse_json(row.try_get(3)?).unwrap_or_default();
        if row.try_get::<_, &str>(2)? != "plugin" || connects(call, id, &config) {
            tools.add("capability", id, row.try_get(1)?);
        }
    }
    // An allowed app stays listed after its accounts are gone, so that it can still be taken off.
    for app in allowed.iter().filter_map(|key| key.strip_prefix("app:")) {
        tools.add("app", app, app);
    }
    Ok(tools.listed)
}

/// The policy as the member sees it; an owner also gets the tools they could allow.
pub async fn view(call: &Call) -> Result<Value, Error> {
    let actor = &call.actor;
    let policy = Policy::of(&call.db, &actor.space_id).await?;
    let owner = is_owner(&call.db, &actor.space_id, &actor.user_id).await?;
    let mut shown = policy.shown();
    shown.insert("canEdit", owner);
    if owner {
        let allowed = policy.allowed_tools.unwrap_or_default();
        shown.insert("tools", tools(call, &allowed).await?);
    }
    Ok(shown.into())
}
