//! Refuses connecting tools that the organization or the Space's owner keeps members from. Mirrors
//! `assertPersonalToolAllowed`, `assertToolAllowed` and `assertMcpConnectionAllowed` in
//! `packages/db/src/spaces/space-policy.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;

use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::spaces::is_owner;
use crate::spaces::policy::Policy;

fn refused(message: &str) -> Error {
    ClientError::new(Kind::Forbidden, message).into()
}

/// Refuses a server of the member's own, on its own or as part of a plugin.
async fn assert_personal(db: &impl Queries, space: &str, of_plugin: bool) -> Result<(), Error> {
    let sql = r#"SELECT organization."allowPersonalMcp", organization."allowPersonalPlugins"
        FROM "spaces" AS space JOIN "organization" AS organization ON organization."id" = space."organizationId"
        WHERE space."id" = $1"#;
    let row = db.first(sql, &[&space]).await?.ok_or(Error::Missing)?;
    if !row.try_get::<_, bool>(0)? {
        return Err(refused("Your organization only allows shared MCP servers."));
    }
    if of_plugin && !row.try_get::<_, bool>(1)? {
        return Err(refused("Your organization only allows shared plugins."));
    }
    Ok(())
}

/// A server as what limits members knows it.
pub struct Server {
    pub id: String,
    pub install: Option<String>,
    pub is_shared: bool,
}

/// Refuses connecting this server. An owner of the Space passes its own limits.
pub async fn assert_server(db: &impl Queries, actor: &Actor, server: &Server) -> Result<(), Error> {
    if !server.is_shared {
        assert_personal(db, &actor.space_id, server.install.is_some()).await?;
    }
    let policy = Policy::of(db, &actor.space_id).await?;
    let install = server.install.as_ref().map(|id| format!("capability:{id}"));
    let is_allowed = policy.allowed_tools.is_none_or(|allowed| {
        allowed.contains(&format!("mcp:{}", server.id))
            || install.is_some_and(|install| allowed.contains(&install))
    });
    if is_allowed || is_owner(db, &actor.space_id, &actor.user_id).await? {
        return Ok(());
    }
    Err(refused("This Space's owner hasn't allowed this tool"))
}
