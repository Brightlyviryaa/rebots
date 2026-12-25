//! In which Spaces a member's skills, connectors and plugins are available. Mirrors
//! `apps/api/src/routes/availability.ts`, `spaces/name-claims.ts` and the changing half of
//! `integrations/organization-server-spaces.ts`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind as Refusal};
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, THREAD_LOCK_TRANSACTION, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::ok;
use crate::auth::session::Actor;
use crate::organizations::{self, GUEST, lock};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "availability/set" => set,
    "availability/items" => items,
    "availability/chooseForSpace" => choose_for_space,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Install,
    Server,
    Skill,
}

impl Kind {
    fn parse(name: &str) -> Self {
        match name {
            "mcpServer" => Self::Server,
            "skill" => Self::Skill,
            _ => Self::Install,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Server => "mcpServer",
            Self::Skill => "skill",
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Install => r#""capability_installs""#,
            Self::Server => r#""mcp_servers""#,
            Self::Skill => r#""agent_skills""#,
        }
    }

    /// The further Spaces of an item: the table, and its column for the item.
    fn placed(self) -> (&'static str, &'static str) {
        match self {
            Self::Install => (r#""capability_install_spaces""#, r#""installId""#),
            Self::Server => (r#""mcp_server_spaces""#, r#""serverId""#),
            Self::Skill => (r#""agent_skill_spaces""#, r#""skillId""#),
        }
    }

    /// The columns of an item, with nothing for one this kind does not have.
    fn columns(self) -> String {
        let (placed, id) = self.placed();
        let secret = match self {
            Self::Skill => "NULL::text",
            _ => r#"item."secretId""#,
        };
        let (named, account_of) = match self {
            Self::Install => (r#"item."name""#, "NULL::text"),
            Self::Server => (r#"item."slug""#, r#"item."accountOfId""#),
            Self::Skill => (r#"item."name""#, "NULL::text"),
        };
        format!(
            r#"item."id", item."name", item."spaceId", item."userId", item."allSpaces", {secret}, {named}, {account_of},
                ARRAY(SELECT placed."spaceId" FROM {placed} AS placed WHERE placed.{id} = item."id" ORDER BY placed."spaceId")"#
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Availability {
    all_spaces: bool,
    /// Starting with the Space the item was added in.
    spaces: Vec<String>,
}

impl Availability {
    fn overlaps(&self, other: &Self) -> bool {
        self.all_spaces
            || other.all_spaces
            || self.spaces.iter().any(|space| other.spaces.contains(space))
    }

    fn shown(self) -> Value {
        let shown: Object = [
            ("allSpaces", Value::from(self.all_spaces)),
            ("spaceIds", self.spaces.into()),
        ]
        .into_iter()
        .collect();
        shown.into()
    }
}

/// A member's own item.
struct Item {
    kind: Kind,
    id: String,
    name: String,
    home: String,
    secret: Option<String>,
    /// What must stay unique wherever its owner sees it.
    claimed: String,
    /// The server this is only a further account of.
    account_of: Option<String>,
    availability: Availability,
}

fn availability(home: Option<&str>, all_spaces: bool, further: Vec<String>) -> Availability {
    let further = further.into_iter();
    let further = further.filter(|space| Some(space.as_str()) != home);
    Availability {
        all_spaces,
        spaces: home.map(str::to_owned).into_iter().chain(further).collect(),
    }
}

/// Nothing for an organization's item, which is never placed in Spaces.
fn item(kind: Kind, row: &Row) -> Result<Option<Item>, Error> {
    let home: Option<String> = row.try_get(2)?;
    let owner: Option<String> = row.try_get(3)?;
    let (Some(home), Some(_)) = (home.filter(|home| !home.is_empty()), owner) else {
        return Ok(None);
    };
    Ok(Some(Item {
        kind,
        id: row.try_get(0)?,
        name: row.try_get(1)?,
        availability: availability(Some(&home), row.try_get(4)?, row.try_get(8)?),
        home,
        secret: row.try_get(5)?,
        claimed: row.try_get(6)?,
        account_of: row.try_get(7)?,
    }))
}

async fn items_where(
    db: &impl Queries,
    kind: Kind,
    condition: &str,
    params: &[&dyn Param],
) -> Result<Vec<Item>, Error> {
    let sql = format!(
        "SELECT {} FROM {} AS item WHERE {condition}",
        kind.columns(),
        kind.table()
    );
    let rows = db.rows(&sql, params).await?;
    let items = rows.iter().filter_map(|row| item(kind, row).transpose());
    items.collect()
}

fn not_found() -> Error {
    ClientError::new(Refusal::NotFound, "Not Found").into()
}

/// The Spaces the member belongs to that are not being deleted.
async fn own_spaces(db: &impl Queries, actor: &Actor) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT member."spaceId" FROM "space_members" AS member
        JOIN "spaces" AS space ON space."id" = member."spaceId"
        WHERE member."userId" = $1 AND space."deletingAt" IS NULL"#;
    let rows = db.rows(sql, &[&actor.user_id]).await?;
    let spaces = rows.iter().map(|row| Ok(row.try_get(0)?));
    spaces.collect()
}

/// A skill's name or a server's short name must stay unique wherever its owner can see it. The
/// owner's rows in their other Spaces are only reachable across tenants.
async fn require_free_name(
    tx: &Transaction,
    actor: &Actor,
    item: &Item,
    wanted: &Availability,
) -> Result<(), Error> {
    // Held until the change commits, so two Spaces cannot both claim a name at once.
    lock(tx, &format!("names:{}:{}", item.kind.name(), actor.user_id)).await?;
    let elevated = tx.elevate("owner's names across their spaces").await?;
    let (rows, message) = if item.kind == Kind::Skill {
        let sql = r#"SELECT item."spaceId", item."allSpaces", false,
                ARRAY(SELECT placed."spaceId" FROM "agent_skill_spaces" AS placed WHERE placed."skillId" = item."id" ORDER BY placed."spaceId")
            FROM "agent_skills" AS item
            WHERE item."userId" = $1 AND lower(item."name") = lower($2) AND item."id" <> $3"#;
        let params: [&dyn Param; 3] = [&actor.user_id, &item.claimed, &item.id];
        (
            elevated.rows(sql, &params).await?,
            "A skill with that name already exists in one of these spaces.",
        )
    } else {
        // An organization's servers reach every Space its members work in.
        let sql = r#"SELECT item."spaceId", item."allSpaces", item."organizationId" IS NOT NULL,
                ARRAY(SELECT placed."spaceId" FROM "mcp_server_spaces" AS placed WHERE placed."serverId" = item."id" ORDER BY placed."spaceId")
            FROM "mcp_servers" AS item
            WHERE item."slug" = $2 AND item."id" <> $3 AND (item."userId" = $1
                OR EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = item."organizationId"
                    AND "userId" = $1 AND "role" <> $4)
                AND ($5 OR EXISTS (SELECT 1 FROM "spaces" WHERE "organizationId" = item."organizationId"
                    AND "id" = ANY($6))))"#;
        (
            elevated
                .rows(
                    sql,
                    &[
                        &actor.user_id,
                        &item.claimed,
                        &item.id,
                        &GUEST,
                        &wanted.all_spaces,
                        &wanted.spaces,
                    ],
                )
                .await?,
            "An MCP server with that name already exists in one of these spaces.",
        )
    };
    elevated.restore().await?;
    for row in &rows {
        let home: Option<String> = row.try_get(0)?;
        let taken = availability(home.as_deref(), row.try_get(1)?, row.try_get(3)?);
        if row.try_get(2)? || taken.overlaps(wanted) {
            return Err(ClientError::new(Refusal::Conflict, message).into());
        }
    }
    Ok(())
}

/// Writes where one item is available. Its secret is the account's once more than one Space reads
/// it.
async fn apply(
    tx: &Transaction,
    actor: &Actor,
    item: &Item,
    wanted: &Availability,
) -> Result<(), Error> {
    let (Some(home), further) = (wanted.spaces.first(), wanted.spaces.iter().skip(1)) else {
        return Ok(());
    };
    let changed = match item.kind {
        Kind::Install => "",
        Kind::Server | Kind::Skill => r#", "updatedAt" = $4"#,
    };
    let sql = format!(
        r#"UPDATE {} SET "spaceId" = $2, "allSpaces" = $3{changed} WHERE "id" = $1"#,
        item.kind.table()
    );
    let now = Timestamp::now();
    let mut params: Vec<&dyn Param> = vec![&item.id, home, &wanted.all_spaces];
    if !changed.is_empty() {
        params.push(&now);
    }
    tx.execute(&sql, &params).await?;
    let (table, id) = item.kind.placed();
    let sql = format!("DELETE FROM {table} WHERE {id} = $1");
    tx.execute(&sql, &[&item.id]).await?;
    let further: Vec<String> = further.cloned().collect();
    if !further.is_empty() {
        let sql = format!(
            r#"INSERT INTO {table} ({id}, "spaceId", "userId") SELECT $1, space, $2 FROM unnest($3::text[]) AS space"#
        );
        tx.execute(&sql, &[&item.id, &actor.user_id, &further])
            .await?;
    }
    if let Some(secret) = &item.secret {
        let only = (!wanted.all_spaces && further.is_empty()).then_some(home);
        let sql = r#"UPDATE "secrets" SET "spaceId" = $3 WHERE "id" = $1 AND "userId" = $2"#;
        tx.execute(sql, &[secret, &actor.user_id, &only]).await?;
    }
    Ok(())
}

/// Puts one of the member's items in every Space or exactly the chosen ones. The transaction
/// already reaches every row, because an item can move between Spaces.
async fn place(
    tx: &Transaction,
    actor: &Actor,
    item: &Item,
    wanted: Availability,
) -> Result<Availability, Error> {
    let mut seen = HashSet::new();
    let mut spaces = wanted.spaces;
    spaces.retain(|space| seen.insert(space.clone()));
    let home = if wanted.all_spaces || spaces.contains(&item.home) {
        item.home.clone()
    } else if spaces.contains(&actor.space_id) {
        actor.space_id.clone()
    } else {
        spaces.first().unwrap_or(&item.home).clone()
    };
    let wanted = availability(Some(&home), wanted.all_spaces, spaces);
    let owned = |condition: &str| format!(r#"{condition} AND item."userId" = $2"#);
    let params: [&dyn Param; 2] = [&item.id, &actor.user_id];
    // What goes wherever the item does, after the item itself.
    let mut following = Vec::new();
    match item.kind {
        Kind::Skill => require_free_name(tx, actor, item, &wanted).await?,
        Kind::Server => {
            // Adding an account holds this lock, so the list below has every account.
            lock(tx, &format!("names:mcpServer:{}", actor.user_id)).await?;
            let accounts = owned(r#"item."accountOfId" = $1"#);
            following = items_where(tx, Kind::Server, &accounts, &params).await?;
            // Each row's secret is rewritten below; in id order, as an address change takes them.
            let mut ids = vec![&item.id];
            ids.extend(following.iter().map(|account| &account.id));
            ids.sort_unstable();
            for id in ids {
                let sql = "SELECT pg_advisory_xact_lock(hashtext('mcp-oauth-material'), hashtext($1))::text";
                tx.rows(sql, &[id]).await?;
            }
        }
        Kind::Install => {
            let parts = owned(r#"item."installId" = $1"#);
            following = items_where(tx, Kind::Skill, &parts, &params).await?;
            following.extend(items_where(tx, Kind::Server, &parts, &params).await?);
        }
    }
    if item.kind == Kind::Server {
        require_free_name(tx, actor, item, &wanted).await?;
    }
    for part in &following {
        require_free_name(tx, actor, part, &wanted).await?;
    }
    apply(tx, actor, item, &wanted).await?;
    for part in &following {
        apply(tx, actor, part, &wanted).await?;
    }
    Ok(wanted)
}

fn requested(input: &Value) -> Availability {
    let spaces = input.at("spaceIds").as_array().unwrap_or_default().iter();
    Availability {
        all_spaces: input.at("allSpaces").is_truthy(),
        spaces: spaces
            .filter_map(|space| Some(space.as_str()?.to_owned()))
            .collect(),
    }
}

/// Changes where an organization's server is available, for its admins. Nothing when the server is
/// not an organization's.
async fn set_shared(
    call: &Call,
    id: &str,
    wanted: &Availability,
) -> Result<Option<Availability>, Error> {
    let actor = &call.actor;
    let tx = call.db.begin(Options::default()).await?;
    let Some(organization) = organizations::lock_managed(&tx, actor).await? else {
        let shared = organizations::shares_server(&tx, actor, id).await?;
        tx.commit().await?;
        return if shared {
            Err(organizations::admin_required().into())
        } else {
            Ok(None)
        };
    };
    let elevated = tx
        .elevate("change organization server access as admin")
        .await?;
    let sql = r#"SELECT 1 FROM "mcp_servers" WHERE "id" = $1 AND "organizationId" = $2"#;
    let found = elevated.first(sql, &[&id, &organization]).await?;
    if found.is_none() {
        elevated.restore().await?;
        tx.commit().await?;
        return Ok(None);
    }
    let mut spaces = wanted.spaces.clone();
    let mut seen = HashSet::new();
    spaces.retain(|space| !wanted.all_spaces && seen.insert(space.clone()));
    if !spaces.is_empty() {
        let sql = r#"SELECT "id" FROM "spaces"
            WHERE "id" = ANY($1) AND "organizationId" = $2 AND "deletingAt" IS NULL"#;
        let live = elevated.rows(sql, &[&spaces, &organization]).await?;
        if live.len() != spaces.len() {
            return Err(ClientError::new(Refusal::NotFound, "Space not found").into());
        }
    }
    let sql =
        r#"UPDATE "mcp_servers" SET "organizationWide" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
    let params: [&dyn Param; 3] = [&id, &wanted.all_spaces, &Timestamp::now()];
    elevated.execute(sql, &params).await?;
    let sql = r#"DELETE FROM "organization_mcp_server_spaces" WHERE "serverId" = $1"#;
    elevated.execute(sql, &[&id]).await?;
    let sql = r#"INSERT INTO "organization_mcp_server_spaces" ("serverId", "spaceId")
        SELECT $1, space FROM unnest($2::text[]) AS space"#;
    elevated.execute(sql, &[&id, &spaces]).await?;
    elevated.restore().await?;
    tx.commit().await?;
    call.services
        .signals
        .organization_capabilities_changed(&organization);
    if wanted.all_spaces {
        spaces = vec![actor.space_id.clone()];
    }
    Ok(Some(Availability {
        all_spaces: wanted.all_spaces,
        spaces,
    }))
}

/// Makes an item the member can see here available in every Space or exactly the chosen ones. A
/// plugin's skills and connectors follow it. When the Space an item was added in is no longer
/// chosen, it moves to the first chosen one.
async fn set(call: Call, input: Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let kind = Kind::parse(input.at("kind").as_str().unwrap_or_default());
    let id = input.at("id").as_str().unwrap_or_default();
    let wanted = requested(&input);
    if kind == Kind::Server
        && let Some(shared) = set_shared(&call, id, &wanted).await?
    {
        return Ok(shared.shown());
    }
    if wanted.spaces.is_empty() {
        return Err(ClientError::new(Refusal::BadRequest, "Choose a space").into());
    }
    let tx = call.db.begin(Options::default()).await?;
    // A change of a plugin's parts holds this lock while it adds parts where the plugin is.
    if kind == Kind::Install {
        lock(&tx, &format!("plugin:{}", actor.user_id)).await?;
    }
    let own = own_spaces(&tx, actor).await?;
    if !wanted.spaces.iter().all(|space| own.contains(space)) {
        return Err(not_found());
    }
    // A plugin's own skills and connectors are placed through the plugin.
    let placeable = match kind {
        Kind::Skill => r#"AND item."source" = 'user'"#,
        Kind::Server => r#"AND item."installId" IS NULL"#,
        Kind::Install => "",
    };
    let (placed, column) = kind.placed();
    let visible = format!(
        r#"item."id" = $1 AND item."userId" = $2 AND (item."spaceId" = $3 OR item."allSpaces"
            OR EXISTS (SELECT 1 FROM {placed} AS placed WHERE placed.{column} = item."id" AND placed."spaceId" = $3))
            {placeable}"#
    );
    let params: [&dyn Param; 3] = [&id, &actor.user_id, &actor.space_id];
    let found = items_where(&tx, kind, &visible, &params).await?;
    let item = found.into_iter().next().ok_or_else(not_found)?;
    if item.account_of.as_ref().is_some_and(|of| !of.is_empty()) {
        let message = "An MCP account is available wherever its server is.";
        return Err(ClientError::new(Refusal::BadRequest, message).into());
    }
    let elevated = tx
        .elevate("change where an owner's item is available")
        .await?;
    let placed = place(&elevated, actor, &item, wanted).await?;
    elevated.restore().await?;
    tx.commit().await?;
    Ok(placed.shown())
}

/// The member's own items in every Space, read by owner since most live outside this one.
async fn own_items(db: &impl Queries, actor: &Actor) -> Result<Vec<Item>, Error> {
    let params: [&dyn Param; 1] = [&actor.user_id];
    let mut own = Vec::new();
    for (kind, condition) in [
        (
            Kind::Install,
            r#"item."userId" = $1 AND item."kind" IN ('plugin', 'mcp', 'api', 'graphql') ORDER BY item."name""#,
        ),
        // An account follows its server, so it is never placed on its own.
        (
            Kind::Server,
            r#"item."userId" = $1 AND item."installId" IS NULL AND item."accountOfId" IS NULL ORDER BY item."name""#,
        ),
        (
            Kind::Skill,
            r#"item."userId" = $1 AND item."source" = 'user' ORDER BY item."name""#,
        ),
    ] {
        own.extend(items_where(db, kind, condition, &params).await?);
    }
    Ok(own)
}

async fn items(call: Call, _: Value) -> Result<Value, Error> {
    let system = call.services.db.system("owner's items across their spaces");
    let own = own_items(&system, &call.actor).await?.into_iter();
    let shown = own.map(|item| {
        [
            ("kind", Value::from(item.kind.name())),
            ("id", item.id.into()),
            ("name", item.name.into()),
            ("availability", item.availability.shown()),
        ]
        .into_iter()
        .collect::<Object>()
    });
    Ok(shown.collect::<Vec<_>>().into())
}

/// Makes exactly the chosen items available in one Space, as a new Space's first step. Each keeps
/// its other Spaces; one available everywhere that is left out becomes available in all the others
/// instead.
async fn choose_for_space(call: Call, input: Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let space = input.at("spaceId").as_str().unwrap_or_default();
    let chosen = input.at("items").as_array().unwrap_or_default().iter();
    let chosen: HashSet<(&str, &str)> = chosen
        .filter_map(|entry| Some((entry.at("kind").as_str()?, entry.at("id").as_str()?)))
        .collect();
    let options = Options {
        budget: THREAD_LOCK_TRANSACTION,
        ..Options::default()
    };
    let tx = call.db.begin(options).await?;
    // Choices wait for each other before reading what each will replace.
    lock(&tx, &format!("plugin:{}", actor.user_id)).await?;
    let mut others = own_spaces(&tx, actor).await?;
    if !others.iter().any(|own| own == space) {
        return Err(not_found());
    }
    others.retain(|other| other != space);
    let elevated = tx.elevate("choose owner's items for a space").await?;
    for item in own_items(&*elevated, actor).await? {
        let now = &item.availability;
        let here = now.all_spaces || now.spaces.iter().any(|own| own == space);
        let wanted = chosen.contains(&(item.kind.name(), item.id.as_str()));
        if wanted == here {
            continue;
        }
        let spaces: Vec<String> = if wanted {
            let kept = now.spaces.iter().cloned();
            kept.chain([space.to_owned()]).collect()
        } else if now.all_spaces {
            others.clone()
        } else {
            let kept = now.spaces.iter().filter(|own| *own != space);
            kept.cloned().collect()
        };
        // An item only in this Space has nowhere else to stay; leaving it out is not a removal.
        if spaces.is_empty() {
            continue;
        }
        let next = Availability {
            all_spaces: false,
            spaces,
        };
        place(&elevated, actor, &item, next).await?;
    }
    elevated.restore().await?;
    tx.commit().await?;
    Ok(ok())
}
