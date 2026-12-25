//! Which bots may use an item, in each Space on its own. Mirrors `vault-spaces.ts` and the choices
//! of `vault-access.ts`.

use std::collections::{HashMap, HashSet};

use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;

use super::{Refusal, Scope};
use crate::rpc::error::Error;

pub struct Bot {
    pub id: String,
    pub name: String,
    pub color: String,
    pub avatar_set: String,
    pub archived: bool,
}

/// A Space that uses the member's account vault, with every bot in it.
pub struct Home {
    pub id: String,
    pub name: String,
    pub bots: Vec<Bot>,
}

/// Reads across Spaces, so the caller reads as the system.
pub async fn homes(db: &impl Queries, user_id: &str) -> Result<Vec<Home>, Error> {
    let sql = r#"SELECT member."spaceId", space."name" FROM "space_members" AS member
        JOIN "spaces" AS space ON space."id" = member."spaceId"
        WHERE member."userId" = $1 AND space."deletingAt" IS NULL AND NOT EXISTS (
            SELECT 1 FROM "space_setting_overrides" AS own
            WHERE own."spaceId" = member."spaceId" AND own."userId" = $1 AND own."setting" = 'credentials')
        ORDER BY member."createdAt""#;
    let mut homes = Vec::new();
    for row in db.rows(sql, &[&user_id]).await? {
        homes.push(Home {
            id: row.try_get(0)?,
            name: row.try_get(1)?,
            bots: Vec::new(),
        });
    }
    let ids: Vec<_> = homes.iter().map(|home| home.id.clone()).collect();
    let sql = r#"SELECT "spaceId", "id", "name", "color", "avatarSet", "archivedAt" IS NOT NULL FROM "bots"
        WHERE "spaceId" = ANY($1) ORDER BY "pinned" DESC, "position", "createdAt""#;
    let mut bots: HashMap<String, Vec<Bot>> = HashMap::new();
    for row in db.rows(sql, &[&ids]).await? {
        bots.entry(row.try_get(0)?).or_default().push(Bot {
            id: row.try_get(1)?,
            name: row.try_get(2)?,
            color: row.try_get(3)?,
            avatar_set: row.try_get(4)?,
            archived: row.try_get(5)?,
        });
    }
    for home in &mut homes {
        home.bots = bots.remove(&home.id).unwrap_or_default();
    }
    Ok(homes)
}

/// The bots that may use an item: all of them unless some Space limits it.
#[derive(Default)]
pub struct Allowed {
    pub limited: bool,
    pub bots: Vec<String>,
}

/// Of these items, the Spaces that limit each and the bots chosen there.
struct Choices {
    limits: HashSet<(String, String)>,
    chosen: HashMap<(String, String), Vec<String>>,
}

impl Choices {
    async fn read(
        db: &impl Queries,
        user_id: &str,
        spaces: &[String],
        items: &[String],
    ) -> Result<Self, Error> {
        let at = r#""userId" = $1 AND "spaceId" = ANY($2) AND "credentialId" = ANY($3)"#;
        let sql = format!(
            r#"SELECT "credentialId", "spaceId" FROM "vault_credential_limits" WHERE {at}"#
        );
        let mut limits = HashSet::new();
        for row in db.rows(&sql, &[&user_id, &spaces, &items]).await? {
            limits.insert((row.try_get(0)?, row.try_get(1)?));
        }
        let sql = format!(
            r#"SELECT "credentialId", "spaceId", "botId" FROM "vault_credential_bots" WHERE {at}"#
        );
        let mut chosen: HashMap<_, Vec<_>> = HashMap::new();
        for row in db.rows(&sql, &[&user_id, &spaces, &items]).await? {
            let at = (row.try_get(0)?, row.try_get(1)?);
            chosen.entry(at).or_default().push(row.try_get(2)?);
        }
        Ok(Self { limits, chosen })
    }

    /// The bots chosen for an item in a Space that limits it. A choice left behind by an earlier
    /// save where nothing limits the item is none.
    fn within(&self, item: &str, space: &str) -> Option<Vec<String>> {
        let at = (item.to_owned(), space.to_owned());
        let limited = self.limits.contains(&at);
        limited.then(|| self.chosen.get(&at).cloned().unwrap_or_default())
    }
}

impl Scope<'_> {
    /// Whether a call is about the account's items as every Space that uses them sees them.
    async fn reaches_every_space(&self, db: &impl Queries) -> Result<bool, Error> {
        Ok(self.every_space && self.vault(db).await?.space_id.is_none())
    }
}

/// The bots that may use each of the items, in the order given.
pub async fn allowed(scope: &Scope<'_>, items: &[String]) -> Result<Vec<Allowed>, Error> {
    let actor = &scope.call.actor;
    if !scope.reaches_every_space(&scope.call.db).await? {
        let spaces = std::slice::from_ref(&actor.space_id);
        let choices = Choices::read(&scope.call.db, &actor.user_id, spaces, items).await?;
        let allowed = |item: &String| match choices.within(item, &actor.space_id) {
            Some(bots) => Allowed {
                limited: true,
                bots,
            },
            None => Allowed::default(),
        };
        return Ok(items.iter().map(allowed).collect());
    }
    let db = &scope.call.services.db;
    let system = db.system("an account item's bots in every Space that uses it");
    let homes = homes(&system, &actor.user_id).await?;
    let spaces: Vec<_> = homes.iter().map(|home| home.id.clone()).collect();
    let choices = Choices::read(&system, &actor.user_id, &spaces, items).await?;
    let allowed = |item: &String| {
        let chosen = |home: &Home| choices.within(item, &home.id);
        if homes.iter().all(|home| chosen(home).is_none()) {
            return Allowed::default();
        }
        let active = |home: &Home| {
            let bots = home.bots.iter().filter(|bot| !bot.archived);
            bots.map(|bot| bot.id.clone()).collect()
        };
        let bots = homes
            .iter()
            .flat_map(|home| chosen(home).unwrap_or_else(|| active(home)));
        Allowed {
            limited: true,
            bots: bots.collect(),
        }
    };
    Ok(items.iter().map(allowed).collect())
}

/// What a save says about an item's bots. `bots` limits it to those; `all` lets every bot use it and
/// forgets the choice, and when false alone keeps the bots chosen before. Without either, nothing
/// changes.
#[derive(Default)]
pub struct Choice {
    pub all: Option<bool>,
    pub bots: Option<Vec<String>>,
}

fn unknown() -> Refusal {
    Refusal::given("Choose from your bots in this Space")
}

/// Saves the choice for this Space, or for every Space that uses the account's vault.
pub async fn choose(
    tx: &Transaction,
    scope: &Scope<'_>,
    item: &str,
    choice: &Choice,
) -> Result<(), Refusal> {
    if choice.all.is_none() && choice.bots.is_none() {
        return Ok(());
    }
    if scope.reaches_every_space(tx).await? {
        let system = tx
            .elevate("choose an account item's bots in every Space")
            .await?;
        choose_everywhere(tx, &scope.call.actor.user_id, item, choice).await?;
        return Ok(system.restore().await?);
    }
    let actor = &scope.call.actor;
    if let Some(bots) = &choice.bots
        && !bots.is_empty()
        && choice.all != Some(true)
    {
        let here = Scope::new(scope.call, None).vault(tx).await?;
        let sql = r#"SELECT count(*) = (SELECT count(DISTINCT id) FROM unnest($2::text[]) AS id)
            FROM "bots" WHERE "spaceId" = $1 AND "id" = ANY($2)"#;
        let known = tx.first(sql, &[&actor.space_id, bots]).await?;
        let known = known.is_some_and(|row| row.try_get(0).unwrap_or(false));
        if !known || here != scope.vault(tx).await? {
            return Err(unknown());
        }
    }
    limit(tx, (&actor.user_id, &actor.space_id), item, choice).await
}

/// Limits an item to the chosen bots in each Space that uses the account's vault, so that a Space
/// none of them is in gives it to none.
async fn choose_everywhere(
    tx: &Transaction,
    user_id: &str,
    item: &str,
    choice: &Choice,
) -> Result<(), Refusal> {
    let homes = homes(tx, user_id).await?;
    let known = |id: &String| {
        homes
            .iter()
            .any(|home| home.bots.iter().any(|bot| bot.id == *id))
    };
    if choice.bots.iter().flatten().any(|id| !known(id)) {
        return Err(unknown());
    }
    let sql = r#"SELECT "spaceId" FROM "vault_credential_limits" WHERE "userId" = $1 AND "credentialId" = $2"#;
    let rows = tx.rows(sql, &[&user_id, &item]).await?;
    let limited = rows.iter().map(|row| row.try_get(0));
    let limited = limited.collect::<Result<HashSet<String>, _>>()?;
    for home in &homes {
        let chosen = |bots: &Vec<String>| -> Vec<String> {
            let here = bots
                .iter()
                .filter(|id| home.bots.iter().any(|bot| bot.id == **id));
            here.cloned().collect()
        };
        let bots = choice.bots.as_ref().map(chosen);
        // The list shows a Space that does not limit the item as all its active bots. With all of
        // them still chosen it stays that way, so that bots added there later can use the item too.
        let still_all = bots.as_ref().is_some_and(|bots| {
            let mut all = home.bots.iter();
            all.all(|bot| bot.archived || bots.contains(&bot.id))
        });
        if still_all && choice.all != Some(true) && !limited.contains(&home.id) {
            continue;
        }
        let choice = Choice {
            all: choice.all,
            bots,
        };
        limit(tx, (user_id, &home.id), item, &choice).await?;
    }
    Ok(())
}

async fn limit(
    tx: &Transaction,
    (user_id, space_id): (&str, &str),
    item: &str,
    choice: &Choice,
) -> Result<(), Refusal> {
    let forget = r#"DELETE FROM "vault_credential_bots"
        WHERE "userId" = $1 AND "spaceId" = $2 AND "credentialId" = $3 AND "botId" <> ALL($4)"#;
    let none = Vec::<String>::new();
    // A choice of bots is never kept without the limit it serves, so the two cannot drift apart.
    if choice.all == Some(true) {
        let sql = r#"DELETE FROM "vault_credential_limits" WHERE "userId" = $1 AND "spaceId" = $2 AND "credentialId" = $3"#;
        tx.execute(sql, &[&user_id, &space_id, &item]).await?;
        tx.execute(forget, &[&user_id, &space_id, &item, &none])
            .await?;
        return Ok(());
    }
    let sql = r#"INSERT INTO "vault_credential_limits" ("id", "credentialId", "userId", "spaceId")
        VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"#;
    let id = row_id::create()?;
    let limited = tx.execute(sql, &[&id, &item, &user_id, &space_id]).await? > 0;
    let bots = match &choice.bots {
        Some(bots) => bots,
        // Newly limited, the item starts from no bots: what an earlier save left behind on an
        // unlimited item was never a choice.
        None if limited => &none,
        None => return Ok(()),
    };
    tx.execute(forget, &[&user_id, &space_id, &item, bots])
        .await?;
    let ids = bots.iter().map(|_| row_id::create());
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    let sql = r#"INSERT INTO "vault_credential_bots" ("id", "credentialId", "botId", "userId", "spaceId")
        SELECT made."id", $3, made."bot", $4, $5 FROM unnest($1::text[], $2::text[]) AS made("id", "bot")
        ON CONFLICT DO NOTHING"#;
    tx.execute(sql, &[&ids, bots, &item, &user_id, &space_id])
        .await?;
    Ok(())
}
