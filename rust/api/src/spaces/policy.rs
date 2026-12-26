//! The limits a Space's owner sets for everyone in it. Mirrors `readSpacePolicy` in
//! `packages/db/src/spaces/space-policy.ts` and `apps/api/src/spaces/space-policy.ts`.

use std::collections::{BTreeSet, HashSet};

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{parse_json, trim};
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use super::{is_owner, require_owner};
use crate::auth::audit::{Change, Place};
use crate::auth::session::Actor;
use crate::models::secret::texts;
use crate::organizations::{GUEST, live, lock};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

const CONFIG: StoredShape<'static> = StoredShape {
    table: "capability_installs",
    name: "config",
    shape: "",
};

#[derive(PartialEq)]
pub struct Policy {
    /// The provider and id of the model every bot runs.
    pub model: Option<(String, String)>,
    pub members_create_bots: bool,
    /// What runs may use; nothing stands for everything.
    pub allowed_tools: Option<Vec<String>>,
}

impl Policy {
    const NONE: Self = Self {
        model: None,
        members_create_bots: true,
        allowed_tools: None,
    };

    fn read(input: &Value) -> Self {
        let model = input.at("model");
        let text = |name: &str| model.at(name).as_str().map(str::to_owned);
        Self {
            model: text("provider").zip(text("modelId")),
            members_create_bots: input.at("membersCreateBots").is_truthy(),
            allowed_tools: texts(input.at("allowedTools")),
        }
    }

    /// A Space without one has none of its limits.
    pub async fn of(db: &impl Queries, space_id: &str) -> Result<Self, Error> {
        let sql = r#"SELECT "modelProvider", "modelId", "membersCreateBots", "restrictTools", "allowedTools"
            FROM "space_policies" WHERE "spaceId" = $1"#;
        let Some(row) = db.first(sql, &[&space_id]).await? else {
            return Ok(Self::NONE);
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

    /// The same, which nobody changes before the transaction ends.
    pub async fn held(tx: &Transaction, space_id: &str) -> Result<Self, Error> {
        let sql = "SELECT pg_advisory_xact_lock_shared(hashtextextended($1, 0))::text";
        tx.rows(sql, &[&format!("space-policy:{space_id}")]).await?;
        Self::of(tx, space_id).await
    }

    /// Whether runs may use what has one of these keys.
    pub fn allows(&self, keys: &[String]) -> bool {
        let allowed = self.allowed_tools.as_ref();
        allowed.is_none_or(|allowed| keys.iter().any(|key| allowed.contains(key)))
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

/// What a policy calls a tool. An app has one name however its case was sent.
pub fn tool_key(kind: &str, id: &str) -> String {
    match kind {
        "app" => format!("app:{}", trim(id).to_lowercase()),
        _ => format!("{kind}:{id}"),
    }
}

impl Tools {
    fn add(&mut self, kind: &str, id: &str, name: &str) {
        let key = tool_key(kind, id);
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

/// The organization that shares things with the member in this Space.
async fn sharing(call: &Call) -> Result<Option<String>, Error> {
    let actor = &call.actor;
    let sql = format!(
        r#"SELECT space."organizationId" FROM "spaces" AS space WHERE space."id" = $1 AND {}
            AND EXISTS (SELECT 1 FROM "member" WHERE "member"."organizationId" = space."organizationId"
                AND "member"."userId" = $2 AND "member"."role" <> $3)"#,
        live(r#"space."organizationId""#)
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
    let row = call.db.first(&sql, &params).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Every tool in use in the Space, whoever connected it, then the other apps it allows.
async fn tools(call: &Call, allowed: &[String]) -> Result<Vec<Value>, Error> {
    let actor = &call.actor;
    let organization = sharing(call).await?;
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

/// Leaves out the servers and installs that nobody in the Space can use, so that allowing someone
/// else's by its id never makes its owner answer to this Space when they change it.
async fn keep_own_tools(call: &Call, allowed: &mut Vec<String>) -> Result<(), Error> {
    if allowed.iter().all(|key| key.starts_with("app:")) {
        return Ok(());
    }
    let organization = sharing(call).await?;
    let reason = "check the tools a Space policy allows";
    let system = call.services.db.system(reason);
    let mut usable: HashSet<String> = HashSet::new();
    for (kind, table, spaces, item) in [
        ("mcp", "mcp_servers", "mcp_server_spaces", "serverId"),
        (
            "capability",
            "capability_installs",
            "capability_install_spaces",
            "installId",
        ),
    ] {
        let ids = allowed.iter().filter_map(|key| key.split_once(':'));
        let ids = ids.filter(|(of, _)| *of == kind).map(|(_, id)| id);
        let ids: Vec<String> = ids.map(str::to_owned).collect();
        let own = in_space(spaces, item);
        let sql = format!(
            r#"SELECT item."id" FROM "{table}" AS item WHERE item."id" = ANY($3) AND {own}"#
        );
        let params: [&dyn Param; 3] = [&call.actor.space_id, &organization, &ids];
        for row in system.rows(&sql, &params).await? {
            usable.insert(tool_key(kind, row.try_get(0)?));
        }
    }
    allowed.retain(|key| key.starts_with("app:") || usable.contains(key));
    Ok(())
}

/// Refuses a newly picked model, as only a server that sells models runs any for everyone, and the
/// TypeScript API saves policies there. One already picked stays.
async fn check_model(call: &Call, policy: &Policy) -> Result<(), Error> {
    let Actor { space_id, user_id } = &call.actor;
    // Saving refuses anyone else, so that only an owner's choice is worth checking.
    if policy.model.is_none() || !is_owner(&call.db, space_id, user_id).await? {
        return Ok(());
    }
    if Policy::of(&call.db, space_id).await?.model == policy.model {
        return Ok(());
    }
    let message = "Choose a model everyone in this Space can use";
    Err(ClientError::new(Kind::BadRequest, message).into())
}

/// How many locks all tools share, so that allowing thousands still takes few.
const TOOL_LOCKS: u32 = 64;

/// Holds tools against being changed by whoever can, until the transaction ends. The locks are
/// taken in order, so that two holders never wait for each other.
pub async fn lock_tools(
    tx: &Transaction,
    keys: impl Iterator<Item = &String>,
) -> Result<(), Error> {
    let slots = keys.filter_map(|key| {
        let digest = digest(key);
        u32::from_str_radix(digest.get(..8)?, 16).ok()
    });
    let slots: BTreeSet<u32> = slots.map(|first| first % TOOL_LOCKS).collect();
    for slot in slots {
        lock(tx, &format!("space-policy-tool:{slot}")).await?;
    }
    Ok(())
}

/// Saves the limits an owner sets. One without any leaves the Space as if it never had a policy.
pub async fn save(call: &Call, input: &Value) -> Result<(), Error> {
    let Actor { space_id, user_id } = &call.actor;
    let mut next = Policy::read(input);
    if let Some(allowed) = &mut next.allowed_tools {
        keep_own_tools(call, allowed).await?;
    }
    check_model(call, &next).await?;
    if let Some(allowed) = &mut next.allowed_tools {
        for key in allowed.iter_mut() {
            if let Some((kind, id)) = key.split_once(':') {
                *key = tool_key(kind, id);
            }
        }
        allowed.sort_by(|one, two| one.encode_utf16().cmp(two.encode_utf16()));
        allowed.dedup();
    }
    let tx = call.db.begin(Options::default()).await?;
    require_owner(&tx, space_id, user_id).await?;
    lock(&tx, &format!("space-policy:{space_id}")).await?;
    let before = Policy::of(&tx, space_id).await?;
    // A server being moved holds these, so that it is moved wholly before this allows it or after.
    let had: HashSet<&String> = before.allowed_tools.iter().flatten().collect();
    let allowed = next.allowed_tools.iter().flatten();
    let new = allowed.filter(|key| !key.starts_with("app:") && !had.contains(key));
    lock_tools(&tx, new).await?;
    if before == next {
        tx.commit().await?;
        return Ok(());
    }
    let (provider, model) = next.model.clone().unzip();
    let tools = next.allowed_tools.clone();
    let count = tools.as_ref().map(Vec::len);
    if next == Policy::NONE {
        let sql = r#"DELETE FROM "space_policies" WHERE "spaceId" = $1"#;
        tx.execute(sql, &[space_id]).await?;
    } else {
        let sql = r#"INSERT INTO "space_policies" ("spaceId", "modelProvider", "modelId",
                "membersCreateBots", "restrictTools", "allowedTools", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT ("spaceId") DO UPDATE SET
                "modelProvider" = EXCLUDED."modelProvider", "modelId" = EXCLUDED."modelId",
                "membersCreateBots" = EXCLUDED."membersCreateBots",
                "restrictTools" = EXCLUDED."restrictTools",
                "allowedTools" = EXCLUDED."allowedTools", "updatedAt" = EXCLUDED."updatedAt""#;
        let params: [&dyn Param; 7] = [
            space_id,
            &provider,
            &model,
            &next.members_create_bots,
            &tools.is_some(),
            &tools.unwrap_or_default(),
            &Timestamp::now(),
        ];
        tx.execute(sql, &params).await?;
    }
    let change = Change {
        action: "space.policy.changed",
        place: Place::Space(space_id),
        target: Some(("space", space_id)),
        label: None,
        metadata: json!({
            "modelProvider": provider,
            "modelId": model,
            "membersCreateBots": next.members_create_bots,
            "toolsRestricted": next.allowed_tools.is_some(),
            "allowedToolCount": count,
        }),
    };
    change.append(&tx, user_id, &call.caller).await?;
    tx.commit().await?;
    Ok(())
}
