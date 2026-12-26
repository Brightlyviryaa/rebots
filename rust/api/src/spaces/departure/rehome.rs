//! What a person made available in several of their Spaces, when the one it lives in goes or they
//! leave it. Mirrors `rehomeSharedItems` in `packages/db/src/spaces/spaces.ts`.

use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::fallback;
use crate::rpc::error::Error;

/// A kind of thing, with the table of the Spaces it is available in.
struct Table {
    items: &'static str,
    spaces: &'static str,
    /// The column of that table that names the item.
    item: &'static str,
    /// What tells the item from others of the person in a Space.
    name: &'static str,
    dated: bool,
}

const SERVERS: Table = Table {
    items: "mcp_servers",
    spaces: "mcp_server_spaces",
    item: "serverId",
    name: r#"item."slug""#,
    dated: true,
};
const SKILLS: Table = Table {
    items: "agent_skills",
    spaces: "agent_skill_spaces",
    item: "skillId",
    name: r#"lower(item."name")"#,
    dated: true,
};
const PLUGINS: Table = Table {
    items: "capability_installs",
    spaces: "capability_install_spaces",
    item: "installId",
    name: "NULL::text",
    dated: false,
};

/// An item that is available elsewhere.
struct Item {
    id: String,
    name: Option<String>,
    /// The plugin it came with.
    plugin: Option<String>,
    home: Option<String>,
}

impl Table {
    /// Where each item can live from now on: a Space it was chosen for, or for one that is available
    /// in all of them the one the person sees next.
    async fn shared(
        &self,
        tx: &Transaction,
        space: &str,
        user: &str,
        next: Option<&str>,
    ) -> Result<Vec<Item>, Error> {
        let Self {
            items,
            spaces,
            item,
            name,
            ..
        } = self;
        let plugin = if self.dated {
            r#"item."installId""#
        } else {
            "NULL::text"
        };
        let sql = format!(
            r#"SELECT item."id", {name}, {plugin}, CASE WHEN item."allSpaces" THEN $3 ELSE
                (SELECT chosen."spaceId" FROM "{spaces}" AS chosen JOIN "spaces" AS space ON space."id" = chosen."spaceId"
                    WHERE chosen."{item}" = item."id" AND chosen."spaceId" <> $1 AND space."deletingAt" IS NULL
                    ORDER BY chosen."spaceId" LIMIT 1) END
            FROM "{items}" AS item WHERE item."spaceId" = $1 AND item."userId" = $2 AND (item."allSpaces"
                OR EXISTS (SELECT 1 FROM "{spaces}" AS chosen WHERE chosen."{item}" = item."id" AND chosen."spaceId" <> $1))
            ORDER BY item."id""#
        );
        let params: [&dyn Param; 3] = [&space, &user, &next];
        let rows = tx.rows(&sql, &params).await?;
        let found = rows.iter().map(|row| {
            Ok(Item {
                id: row.try_get(0)?,
                name: row.try_get(1)?,
                plugin: row.try_get(2)?,
                home: row.try_get(3)?,
            })
        });
        found.collect()
    }

    /// Whether the person has something by one of these names in the Space.
    async fn is_taken(
        &self,
        tx: &Transaction,
        home: &str,
        user: &str,
        names: &[String],
    ) -> Result<bool, Error> {
        if names.is_empty() {
            return Ok(false);
        }
        let Self { items, name, .. } = self;
        let sql = format!(
            r#"SELECT 1 FROM "{items}" AS item WHERE item."spaceId" = $1 AND item."userId" = $2 AND {name} = ANY($3) LIMIT 1"#
        );
        Ok(tx.first(&sql, &[&home, &user, &names]).await?.is_some())
    }

    /// The names of what came with a plugin.
    async fn of_plugin(&self, tx: &Transaction, plugin: &str) -> Result<Vec<String>, Error> {
        let Self { items, name, .. } = self;
        let sql = format!(r#"SELECT {name} FROM "{items}" AS item WHERE item."installId" = $1"#);
        let rows = tx.rows(&sql, &[&plugin]).await?;
        rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }

    async fn move_to(
        &self,
        tx: &Transaction,
        column: &str,
        id: &str,
        home: &str,
    ) -> Result<(), Error> {
        let Self { items, dated, .. } = self;
        let now = Timestamp::now();
        let mut params: Vec<&dyn Param> = vec![&id, &home];
        let dated = if *dated {
            params.push(&now);
            r#", "updatedAt" = $3"#
        } else {
            ""
        };
        let sql = format!(r#"UPDATE "{items}" SET "spaceId" = $2{dated} WHERE "{column}" = $1"#);
        tx.execute(&sql, &params).await?;
        Ok(())
    }

    /// An item is not also chosen for the Space it lives in.
    async fn settle(&self, tx: &Transaction, id: &str, home: &str) -> Result<(), Error> {
        let Self { spaces, item, .. } = self;
        let sql = format!(r#"DELETE FROM "{spaces}" WHERE "{item}" = $1 AND "spaceId" = $2"#);
        tx.execute(&sql, &[&id, &home]).await?;
        Ok(())
    }
}

/// Moves each item to a Space it is available in already, a plugin with all that came with it. One
/// whose name is taken there stays, and goes with this Space.
pub async fn shared(tx: &Transaction, space: &str, user: &str) -> Result<(), Error> {
    let next = fallback(tx, user, Some(space)).await?;
    let next = next.as_deref();
    let mut found = Vec::with_capacity(3);
    for table in [SERVERS, SKILLS, PLUGINS] {
        let items = table.shared(tx, space, user, next).await?;
        found.push((table, items));
    }
    for (table, items) in &found {
        for item in items {
            let Some(home) = item.home.as_deref().filter(|_| item.plugin.is_none()) else {
                continue;
            };
            let (servers, skills) = match &item.name {
                Some(name) => {
                    let names = std::slice::from_ref(name);
                    if table.is_taken(tx, home, user, names).await? {
                        continue;
                    }
                    (Vec::new(), Vec::new())
                }
                None => (
                    SERVERS.of_plugin(tx, &item.id).await?,
                    SKILLS.of_plugin(tx, &item.id).await?,
                ),
            };
            if SERVERS.is_taken(tx, home, user, &servers).await?
                || SKILLS.is_taken(tx, home, user, &skills).await?
            {
                continue;
            }
            table.move_to(tx, "id", &item.id, home).await?;
            if item.name.is_none() {
                for parts in [SERVERS, SKILLS] {
                    parts.move_to(tx, "installId", &item.id, home).await?;
                }
            }
            table.settle(tx, &item.id, home).await?;
        }
    }
    Ok(())
}
