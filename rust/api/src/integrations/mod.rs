//! Tools that members and their organizations connected. Mirrors `mcpServerIn` in
//! `packages/db/src/spaces/organization-items.ts`, `usableMcpServerIn` and
//! `allowedCapabilityInstallWhere` in `space-policy.ts` beside it.

pub mod apps;
pub mod capabilities;
pub mod connected_prompt;
pub mod connections;
pub mod permits;
pub mod plugins;
pub mod presets;
pub mod servers;
pub mod sources;
pub mod submissions;

use rakazo_db::query::Queries;

use crate::organizations::item_in;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;

/// Whether a provider of managed app connections is set up. Those are still the TypeScript API's.
pub async fn offers_apps(call: &Call) -> Result<bool, Error> {
    if call.services.site.connects_apps {
        return Ok(true);
    }
    // The clients for signing in to tool servers are kept there too.
    let sql = r#"SELECT 1 FROM "integration_provider_configs" WHERE "id" <> $1 LIMIT 1"#;
    let clients = servers::default_clients::ROW;
    Ok(call.db.first(sql, &[&clients]).await?.is_some())
}

/// Holds for a member's own `item` that they use in the Space. `places` names the table and column
/// that list the Spaces it was added to. The parameters are the Space and the member.
fn own_in(item: &str, places: (&str, &str)) -> String {
    let (table, column) = places;
    format!(
        r#"({item}."userId" = $2 AND ({item}."spaceId" = $1 OR {item}."allSpaces" OR EXISTS (
            SELECT 1 FROM "{table}" WHERE "{column}" = {item}."id" AND "spaceId" = $1)))"#
    )
}

/// Holds for a row of "mcp_servers" of the member `$2`'s own that they use in the Space `$1`.
pub fn own_server(item: &str) -> String {
    own_in(item, ("mcp_server_spaces", "serverId"))
}

/// Holds for a row of "mcp_servers" that the member `$2`'s bots reach in the Space `$1`: their own,
/// and those the organization gives this Space.
pub fn server_in(item: &str) -> String {
    format!("({} OR {})", own_server(item), server_shared_in(item))
}

/// The same for those of the organization alone.
pub fn server_shared_in(item: &str) -> String {
    let shared = item_in(item, "$1", "$2");
    format!(
        r#"({shared} AND ({item}."organizationWide" OR EXISTS (
            SELECT 1 FROM "organization_mcp_server_spaces" WHERE "serverId" = {item}."id" AND "spaceId" = $1)))"#
    )
}

/// The same as `own_server` for a row of "capability_installs".
pub fn own_install(item: &str) -> String {
    own_in(item, ("capability_install_spaces", "installId"))
}

/// The same as `server_in` for a row of "capability_installs".
pub fn install_in(item: &str) -> String {
    format!("({} OR {})", own_install(item), item_in(item, "$1", "$2"))
}

/// What the Space's owner and the organization's admins let members' bots use.
pub struct Limits {
    /// The servers and installs allowed by name; nothing allows all.
    allowed: Option<(Vec<String>, Vec<String>)>,
    /// Whether members may connect servers of their own.
    pub personal_servers: bool,
    /// Whether they may add interfaces of their own.
    pub custom_interfaces: bool,
}

impl Limits {
    pub async fn of(db: &impl Queries, space: &str) -> Result<Self, Error> {
        let allowed = Policy::of(db, space).await?.allowed_tools;
        let sql = r#"SELECT organization."allowPersonalMcp", organization."allowCustomApis"
            FROM "spaces" AS space JOIN "organization" AS organization ON organization."id" = space."organizationId"
            WHERE space."id" = $1"#;
        let row = db.first(sql, &[&space]).await?.ok_or(Error::Missing)?;
        let allowed = allowed.map(|allowed| {
            let of = |kind: &str| {
                let ids = allowed.iter().filter_map(|key| key.strip_prefix(kind));
                ids.map(str::to_owned).collect::<Vec<_>>()
            };
            (of("mcp:"), of("capability:"))
        });
        Ok(Self {
            allowed,
            personal_servers: row.try_get(0)?,
            custom_interfaces: row.try_get(1)?,
        })
    }

    /// What `usable_server` and `usable_install` take as their last two parameters.
    pub fn allowed(&self) -> (Option<&[String]>, Option<&[String]>) {
        let allowed = self.allowed.as_ref();
        allowed
            .map(|(servers, installs)| (servers.as_slice(), installs.as_slice()))
            .unzip()
    }

    /// Holds for a row of "capability_installs" that bots may use.
    pub fn usable_install(&self, item: &str) -> String {
        let mut refused = Vec::new();
        if !self.personal_servers {
            refused.push("'mcp'");
        }
        if !self.custom_interfaces {
            refused.extend(["'api'", "'graphql'"]);
        }
        let kinds = match refused.as_slice() {
            [] => "true".to_owned(),
            refused => format!(
                r#"({item}."organizationId" IS NOT NULL OR {item}."kind" NOT IN ({}))"#,
                refused.join(", ")
            ),
        };
        format!(
            r#"({} AND ($4::text[] IS NULL OR {item}."id" = ANY($4)) AND {kinds})"#,
            install_in(item)
        )
    }
}

/// Holds for a row of "mcp_servers" that is the organization's of the Space `$1`, or a member's own
/// where that lets members have some.
pub fn personal_allowed(item: &str) -> String {
    let member = |plugins: &str| {
        format!(
            r#"EXISTS (SELECT 1 FROM "member" JOIN "organization" ON "organization"."id" = "member"."organizationId"
                JOIN "spaces" ON "spaces"."organizationId" = "organization"."id" AND "spaces"."id" = $1
                WHERE "member"."userId" = {item}."userId" AND "organization"."allowPersonalMcp"{plugins})"#
        )
    };
    let (own, of_plugin) = (
        member(""),
        member(r#" AND "organization"."allowPersonalPlugins""#),
    );
    format!(
        r#"({item}."organizationId" IS NOT NULL OR ({item}."installId" IS NULL AND {own}) OR {of_plugin})"#
    )
}

/// Holds for a row of "mcp_servers" that is on and that bots may use. `$3` and `$4` are what
/// `Limits::allowed` answers.
pub fn usable_server(item: &str) -> String {
    format!(
        r#"({item}."enabled" AND {}
            AND ($3::text[] IS NULL OR {item}."id" = ANY($3) OR {item}."installId" = ANY($4))
            AND {})"#,
        server_in(item),
        personal_allowed(item)
    )
}
