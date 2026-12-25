//! What a process checks about its database before it serves. Mirrors the read side of
//! `database/database-access.ts`; the migration step, which sets the roles up, stays with Prisma.

use crate::error::Error;
use crate::query::{Queries, Scoped};

const DOCUMENTATION: &str = "docs/self-host-configuration.md#database-roles";
const UTC: [&str; 9] = [
    "utc",
    "uct",
    "universal",
    "zulu",
    "gmt",
    "gmt+0",
    "gmt-0",
    "gmt0",
    "greenwich",
];

/// Whether the connected login is subject to the row-level security policies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSecurity {
    pub role: String,
    /// Why the policies do not apply to it.
    pub exempt: Option<&'static str>,
    /// Whether the bypass key is not the one the migration step registered.
    pub system_blocked: bool,
}

impl RowSecurity {
    /// Reads it in a system scope, which is also what is checked.
    pub async fn read(system: &Scoped) -> Result<Self, Error> {
        let row = system
            .first(
                "SELECT current_user::text, r.rolsuper, r.rolbypassrls,
                    pg_has_role(current_user, c.relowner, 'USAGE')
                  FROM pg_roles r, pg_class c
                  WHERE r.rolname = current_user AND c.oid = 'public.messages'::regclass",
                &[],
            )
            .await?;
        let Some(row) = row else {
            return Ok(Self {
                role: "unknown".into(),
                exempt: Some("could not read the role"),
                system_blocked: false,
            });
        };
        let exempt = if row.try_get(1)? {
            Some("is a superuser")
        } else if row.try_get(2)? {
            Some("has BYPASSRLS")
        } else if row.try_get(3)? {
            Some("owns the tables")
        } else {
            None
        };
        let system_blocked = if exempt.is_none() {
            let answer = system.first("SELECT app_rls_bypass()", &[]).await?;
            let passes: Option<bool> = answer.map(|row| row.try_get(0)).transpose()?.flatten();
            passes != Some(true)
        } else {
            false
        };
        Ok(Self {
            role: row.try_get(0)?,
            exempt,
            system_blocked,
        })
    }

    pub fn warning(&self) -> Option<String> {
        if self.system_blocked {
            return Some("Background work across Spaces is blocked: DATABASE_URL's password changed since `pnpm db:migrate` last ran. Run it again.".into());
        }
        let reason = self.exempt?;
        Some(format!(
            "Row-level security is not enforced: the app connects as {}, which {reason}. Point DATABASE_URL at a runtime login and DATABASE_MIGRATION_URL at the owner ({DOCUMENTATION}).",
            self.role
        ))
    }
}

/// Warns when sessions do not run in UTC, which every timestamp comparison with now() assumes.
pub async fn time_zone_warning(db: &impl Queries) -> Result<Option<String>, Error> {
    let row = db
        .first(
            "SELECT current_setting('TimeZone'), quote_ident(current_user), quote_ident(current_database())",
            &[],
        )
        .await?;
    let Some(row) = row else { return Ok(None) };
    let zone: String = row.try_get(0)?;
    let lower = zone.to_ascii_lowercase();
    let name = lower.strip_prefix("etc/").unwrap_or(&lower);
    if UTC.contains(&name) {
        return Ok(None);
    }
    let (login, database): (String, String) = (row.try_get(1)?, row.try_get(2)?);
    // A time zone set on the login wins over the database's, so the fix may be either.
    Ok(Some(format!(
        "The database time zone is {zone}, so stored times are compared hours off. As the database owner, run ALTER DATABASE {database} SET timezone TO 'UTC'; if the {login} login has its own time zone, also run ALTER ROLE {login} SET timezone TO 'UTC'."
    )))
}
