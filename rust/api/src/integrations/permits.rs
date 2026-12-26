//! Refuses connecting tools that the organization or the Space's owner keeps members from, and
//! allows those that an owner connects. Mirrors the rules for tools in
//! `packages/db/src/spaces/space-policy.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;
use serde_json::json;

use crate::auth::audit::{Caller, Change, Place};
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::spaces::is_owner;
use crate::spaces::policy::{Policy, lock_tools, tool_key};

/// As many tools as a Space's policy can allow by name.
const MOST: i32 = 5_000;

fn refused(message: &str) -> Error {
    ClientError::new(Kind::Forbidden, message).into()
}

pub fn not_allowed() -> Error {
    refused("This Space's owner hasn't allowed this tool")
}

/// What a member can have of their own, unless their organization keeps them from it.
#[derive(Clone, Copy, PartialEq)]
pub enum Own {
    Server,
    /// With servers in it.
    Plugin,
    /// With nothing but skills.
    PluginSkills,
    Api,
}

pub async fn assert_personal(db: &impl Queries, space: &str, own: Own) -> Result<(), Error> {
    let sql = r#"SELECT organization."allowPersonalMcp", organization."allowPersonalPlugins", organization."allowCustomApis"
        FROM "spaces" AS space JOIN "organization" AS organization ON organization."id" = space."organizationId"
        WHERE space."id" = $1"#;
    let row = db.first(sql, &[&space]).await?.ok_or(Error::Missing)?;
    if matches!(own, Own::Server | Own::Plugin) && !row.try_get::<_, bool>(0)? {
        return Err(refused("Your organization only allows shared MCP servers."));
    }
    if matches!(own, Own::Plugin | Own::PluginSkills) && !row.try_get::<_, bool>(1)? {
        return Err(refused("Your organization only allows shared plugins."));
    }
    if own == Own::Api && !row.try_get::<_, bool>(2)? {
        let message = "Your organization does not allow custom API connections.";
        return Err(refused(message));
    }
    Ok(())
}

/// Refuses connecting a tool that the Space allows by none of its keys. An owner of the Space
/// passes its limits. Something new has no key yet, so that any limit refuses it.
pub async fn assert_tool(db: &impl Queries, actor: &Actor, keys: &[String]) -> Result<(), Error> {
    let policy = Policy::of(db, &actor.space_id).await?;
    if policy.allows(keys) || is_owner(db, &actor.space_id, &actor.user_id).await? {
        return Ok(());
    }
    Err(not_allowed())
}

/// A server as what limits members knows it.
pub struct Server {
    pub id: String,
    pub install: Option<String>,
    pub is_shared: bool,
}

impl Server {
    /// The keys that allow it: its own, and that of the install it came with.
    pub fn keys(&self) -> Vec<String> {
        let install = self.install.as_ref();
        let install = install.map(|install| tool_key("capability", install));
        let own = tool_key("mcp", &self.id);
        std::iter::once(own).chain(install).collect()
    }

    async fn read(db: &impl Queries, id: &str) -> Result<Option<Self>, Error> {
        let sql = r#"SELECT "installId", "organizationId" IS NOT NULL FROM "mcp_servers" WHERE "id" = $1"#;
        let Some(row) = db.first(sql, &[&id]).await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            id: id.to_owned(),
            install: row.try_get(0)?,
            is_shared: row.try_get(1)?,
        }))
    }
}

/// Refuses a server that the organization lets nobody have of their own.
pub async fn assert_organization(
    db: &impl Queries,
    actor: &Actor,
    server: &Server,
) -> Result<(), Error> {
    if server.is_shared {
        return Ok(());
    }
    let own = match server.install {
        Some(_) => Own::Plugin,
        None => Own::Server,
    };
    assert_personal(db, &actor.space_id, own).await
}

/// Refuses connecting this server.
pub async fn assert_server(db: &impl Queries, actor: &Actor, server: &Server) -> Result<(), Error> {
    assert_organization(db, actor, server).await?;
    assert_tool(db, actor, &server.keys()).await
}

/// The same for the server with this id, if it is still there.
pub async fn assert_server_by_id(db: &impl Queries, actor: &Actor, id: &str) -> Result<(), Error> {
    match Server::read(db, id).await? {
        Some(server) => assert_server(db, actor, &server).await,
        None => Ok(()),
    }
}

/// Allows a tool that an owner of the Space connects, so that their bots get it, and refuses
/// anyone else where the Space limits tools. No policy is saved before the transaction ends,
/// which has to be the one that records the connection.
pub async fn allow(
    tx: &Transaction,
    actor: &Actor,
    caller: &Caller,
    keys: &[String],
) -> Result<(), Error> {
    let Actor { space_id, user_id } = actor;
    if Policy::held(tx, space_id).await?.allows(keys) {
        return Ok(());
    }
    let Some(key) = keys.first() else {
        return Err(not_allowed());
    };
    if !is_owner(tx, space_id, user_id).await? {
        return Err(not_allowed());
    }
    // Owners who connect at once share the lock, so that each adds its key in one statement.
    let sql = r#"UPDATE "space_policies" SET "allowedTools" = array_append("allowedTools", $2), "updatedAt" = now()
        WHERE "spaceId" = $1 AND NOT ($2 = ANY("allowedTools")) AND cardinality("allowedTools") < $3"#;
    let params: [&dyn Param; 3] = [space_id, key, &MOST];
    if tx.execute(sql, &params).await? > 0 {
        let change = Change {
            action: "space.policy.changed",
            place: Place::Space(space_id),
            target: Some(("space", space_id)),
            label: None,
            metadata: json!({ "allowedToolAdded": key }),
        };
        return change.append(tx, user_id, caller).await;
    }
    let policy = Policy::of(tx, space_id).await?;
    if policy
        .allowed_tools
        .is_some_and(|allowed| allowed.contains(key))
    {
        return Ok(());
    }
    Err(refused("This Space has reached its tool limit"))
}

/// The same for a server that a member signs in to. The transaction has to be the one that records
/// the sign-in.
pub async fn allow_signed_in(
    tx: &Transaction,
    actor: &Actor,
    caller: &Caller,
    id: &str,
) -> Result<(), Error> {
    let Some(server) = Server::read(tx, id).await? else {
        return Ok(());
    };
    assert_organization(tx, actor, &server).await?;
    allow(tx, actor, caller, &server.keys()).await
}

/// Refuses changing what an allowed tool runs, as moving its server does, unless the member owns
/// every Space that allows it by one of its keys: each would go on running it. No Space starts to
/// allow it before the transaction ends.
pub async fn assert_owns_spaces_allowing(
    tx: &Transaction,
    user: &str,
    keys: &[String],
) -> Result<(), Error> {
    lock_tools(tx, keys.iter()).await?;
    let sql = r#"SELECT 1 FROM "space_policies" AS policy
        WHERE policy."restrictTools" AND policy."allowedTools" && $2
            AND NOT EXISTS (SELECT 1 FROM "space_members" AS member WHERE member."spaceId" = policy."spaceId"
                AND member."userId" = $1 AND member."role" = 'owner')
        LIMIT 1"#;
    let elevated = tx.elevate("Spaces that allow a tool being changed").await?;
    let refuses = elevated.first(sql, &[&user, &keys]).await?;
    elevated.restore().await?;
    match refuses {
        Some(_) => Err(not_allowed()),
        None => Ok(()),
    }
}
