//! Where the skills, connectors and plugins of a member are available. Mirrors
//! `packages/db/src/spaces/availability.ts` and `name-claims.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind as Refusal};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::organizations::{GUEST, lock};
use crate::rpc::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Install,
    Server,
    Skill,
}

impl Kind {
    pub fn parse(name: &str) -> Self {
        match name {
            "mcpServer" => Self::Server,
            "skill" => Self::Skill,
            _ => Self::Install,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Server => "mcpServer",
            Self::Skill => "skill",
        }
    }

    pub fn table(self) -> &'static str {
        match self {
            Self::Install => r#""capability_installs""#,
            Self::Server => r#""mcp_servers""#,
            Self::Skill => r#""agent_skills""#,
        }
    }

    /// The further Spaces of an item: the table, and its column for the item.
    pub fn placed(self) -> (&'static str, &'static str) {
        match self {
            Self::Install => (r#""capability_install_spaces""#, r#""installId""#),
            Self::Server => (r#""mcp_server_spaces""#, r#""serverId""#),
            Self::Skill => (r#""agent_skill_spaces""#, r#""skillId""#),
        }
    }

    /// Holds for a row of `item` that its owner can use in a Space. The parameters hold the owner
    /// and the Space.
    pub fn is_in(self, item: &str, user: &str, space: &str) -> String {
        let (placed, id) = self.placed();
        format!(
            r#"({item}."userId" = {user} AND ({item}."spaceId" = {space} OR {item}."allSpaces"
                OR EXISTS (SELECT 1 FROM {placed} AS placed WHERE placed.{id} = {item}."id" AND placed."spaceId" = {space})))"#
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Availability {
    pub all_spaces: bool,
    /// Starting with the Space the item was added in.
    pub spaces: Vec<String>,
}

impl Availability {
    pub fn new(home: Option<&str>, all_spaces: bool, further: Vec<String>) -> Self {
        let further = further.into_iter();
        let further = further.filter(|space| Some(space.as_str()) != home);
        Self {
            all_spaces,
            spaces: home.map(str::to_owned).into_iter().chain(further).collect(),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.all_spaces
            || other.all_spaces
            || self.spaces.iter().any(|space| other.spaces.contains(space))
    }

    pub fn shown(self) -> Value {
        let shown: Object = [
            ("allSpaces", Value::from(self.all_spaces)),
            ("spaceIds", self.spaces.into()),
        ]
        .into_iter()
        .collect();
        shown.into()
    }
}

/// A skill's name or a server's short name must stay unique wherever its owner can see it. The
/// owner's rows in their other Spaces are only reachable across tenants. `except` is the item that
/// is to have the name.
pub async fn require_free_name(
    tx: &Transaction,
    actor: &Actor,
    kind: Kind,
    name: &str,
    except: &str,
    wanted: &Availability,
) -> Result<(), Error> {
    // Held until the change commits, so two Spaces cannot both claim a name at once.
    lock(tx, &format!("names:{}:{}", kind.name(), actor.user_id)).await?;
    let elevated = tx.elevate("owner's names across their spaces").await?;
    let (rows, message) = if kind == Kind::Skill {
        let sql = r#"SELECT item."spaceId", item."allSpaces", false,
                ARRAY(SELECT placed."spaceId" FROM "agent_skill_spaces" AS placed WHERE placed."skillId" = item."id" ORDER BY placed."spaceId")
            FROM "agent_skills" AS item
            WHERE item."userId" = $1 AND lower(item."name") = lower($2) AND item."id" <> $3"#;
        let params: [&dyn Param; 3] = [&actor.user_id, &name, &except];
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
                        &name,
                        &except,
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
        let taken = Availability::new(home.as_deref(), row.try_get(1)?, row.try_get(3)?);
        if row.try_get(2)? || taken.overlaps(wanted) {
            return Err(ClientError::new(Refusal::Conflict, message).into());
        }
    }
    Ok(())
}
