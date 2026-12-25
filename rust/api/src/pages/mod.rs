//! Who may open a page someone made, and what they may do there. Mirrors
//! `apps/api/src/content/page-collaboration.ts` and `packages/db/src/pages/page-collaboration.ts`.

pub mod links;
pub mod lists;
pub mod sharing;
pub mod sources;
pub mod state;

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::{Isolation, Options, Queries, Transaction};
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::stored::Column;

const IMAGES: Column = Column {
    table: "page_versions",
    name: "images",
    procedure: "pages/get",
    path: &["images"],
};

/// The pictures a version shows, by the names its source gives them.
pub fn images(
    services: &Services,
    version: &str,
    stored: Option<serde_json::Value>,
) -> Option<Value> {
    match stored.map(Value::from) {
        None | Some(Value::Null) => Some(Object::new().into()),
        Some(stored) => IMAGES.read(services, version, &stored),
    }
}

/// How someone who does not own a page was given it: by name, with its whole Space, or both.
pub struct Given {
    /// The grant that names them.
    pub grant: Option<String>,
    pub first_version: i32,
    pub can_edit: bool,
}

/// A page as one person may open it.
pub struct Opened {
    pub id: String,
    pub owner_id: String,
    pub space_id: String,
    pub title: String,
    /// The member whose private chat it was made in.
    pub member_id: Option<String>,
    pub for_people: bool,
    pub version: i32,
    /// Nothing for its owner.
    pub given: Option<Given>,
}

impl Opened {
    pub fn is_owner(&self) -> bool {
        self.given.is_none()
    }

    /// The first version this person may see.
    pub fn since(&self) -> i32 {
        self.given.as_ref().map_or(1, |given| given.first_version)
    }
}

/// Whether the owner, `$2` in the Space `$3`, still has the page `$1`.
const OWNED: &str = r#"page."userId" = $2 AND page."spaceId" = $3
    AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = $3 AND "userId" = $2)
    AND EXISTS (SELECT 1 FROM "user" WHERE "id" = $2 AND "deactivatedAt" IS NULL)"#;

/// Whether the page was shared with `$2`, by name or with their whole Space.
pub const SHARED: &str = r#"page."visibility" = 'people' AND (
    EXISTS (SELECT 1 FROM "page_grants" AS access JOIN "user" AS person ON person."id" = access."userId"
        WHERE access."pageId" = page."id" AND access."userId" = $2
            AND person."deactivatedAt" IS NULL AND person."emailVerified")
    OR page."spaceAccess" IS NOT NULL AND EXISTS (SELECT 1 FROM "space_members" AS member
        JOIN "user" AS person ON person."id" = member."userId"
        WHERE member."spaceId" = page."spaceId" AND member."userId" = $2
            AND person."deactivatedAt" IS NULL))"#;

fn given(row: &Row) -> Result<Option<Given>, Error> {
    let named: Option<(String, i32, String)> = match row.try_get(9)? {
        Some(id) => Some((id, row.try_get(10)?, row.try_get(11)?)),
        None => None,
    };
    let for_space: Option<String> = row.try_get(6)?;
    let for_space = for_space.filter(|access| !access.is_empty());
    let named_can_edit = matches!(&named, Some((_, _, access)) if access == "edit");
    let Some(for_space) = for_space.filter(|_| row.get(8)) else {
        return Ok(named.map(|(grant, first_version, _)| Given {
            grant: Some(grant),
            first_version,
            can_edit: named_can_edit,
        }));
    };
    let first = row.try_get::<_, Option<i32>>(7)?.unwrap_or(1);
    let named_first = named.as_ref().map_or(first, |(_, version, _)| *version);
    Ok(Some(Given {
        grant: named.map(|(id, _, _)| id),
        first_version: first.min(named_first),
        can_edit: for_space == "edit" || named_can_edit,
    }))
}

/// The page, when the actor may open it, or owns it where only owners may do what comes next.
async fn open(
    db: &impl Queries,
    actor: &Actor,
    page: &str,
    owner_only: bool,
) -> Result<Opened, Error> {
    let shared = if owner_only { "false" } else { SHARED };
    let sql = format!(
        r#"SELECT page."userId", page."spaceId", page."title", page."memberUserId",
            page."visibility" = 'people', page."currentVersion", page."spaceAccess",
            page."spaceFirstVersion", EXISTS (SELECT 1 FROM "space_members" AS member
                WHERE member."spaceId" = page."spaceId" AND member."userId" = $2),
            named."id", named."firstVersion", named."access"
        FROM "pages" AS page LEFT JOIN LATERAL (
            SELECT access."id", access."firstVersion", access."access" FROM "page_grants" AS access
                JOIN "user" AS person ON person."id" = access."userId"
                WHERE access."pageId" = page."id" AND access."userId" = $2
                    AND person."deactivatedAt" IS NULL AND person."emailVerified"
                ORDER BY access."firstVersion", access."id" LIMIT 1) AS named ON true
        WHERE page."id" = $1 AND (({OWNED}) OR ({shared}))"#
    );
    let Actor { user_id, space_id } = actor;
    let row = db.first(&sql, &[&page, user_id, space_id]).await?;
    let row = row.ok_or(Error::Missing)?;
    let (owner, space): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let given = if owner == *user_id && space == *space_id {
        None
    } else {
        Some(given(&row)?.ok_or(Error::Missing)?)
    };
    Ok(Opened {
        id: page.to_owned(),
        owner_id: owner,
        space_id: space,
        title: row.try_get(2)?,
        member_id: row.try_get(3)?,
        for_people: row.try_get(4)?,
        version: row.try_get(5)?,
        given,
    })
}

/// A page and the transaction that reads it as it was at one moment.
pub async fn reading(
    call: &Call,
    page: &str,
    owner_only: bool,
) -> Result<(Transaction, Opened), Error> {
    let options = Options {
        isolation: Isolation::RepeatableRead,
        ..Options::default()
    };
    let db = call.services.db.system("authorized page review read");
    let tx = db.begin(options).await?;
    let opened = open(&tx, &call.actor, page, owner_only).await?;
    Ok((tx, opened))
}

/// A page and the transaction that changes it, one at a time with saves, sharing and each other.
pub async fn writing(
    call: &Call,
    page: &str,
    owner_only: bool,
) -> Result<(Transaction, Opened), Error> {
    let db = call.services.db.system("authorized page review write");
    let tx = db.begin(Options::default()).await?;
    open(&tx, &call.actor, page, owner_only).await?;
    let lock = r#"SELECT "id" FROM "pages" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(lock, &[&page]).await?;
    let opened = open(&tx, &call.actor, page, owner_only).await?;
    Ok((tx, opened))
}

/// Whether the page's bot can still be asked to revise it.
pub async fn can_be_revised(db: &impl Queries, page: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "pages" AS page
        JOIN "user" AS owner ON owner."id" = page."userId"
        JOIN "bots" AS bot ON bot."id" = page."botId"
        JOIN "space_members" AS member
            ON member."spaceId" = page."spaceId" AND member."userId" = page."userId"
        WHERE page."id" = $1 AND owner."deactivatedAt" IS NULL AND bot."archivedAt" IS NULL
            AND bot."spaceId" = page."spaceId""#;
    Ok(db.first(sql, &[&page]).await?.is_some())
}

/// With the page locked, discards what these grants asked of its bot before it can be published.
pub async fn cancel_requests(tx: &Transaction, grants: &[String]) -> Result<(), Error> {
    let sql = r#"UPDATE "page_revision_requests"
        SET "status" = 'cancelled', "draftSource" = NULL, "draftCode" = NULL
        WHERE "grantId" = ANY($1) AND "status" IN ('pending', 'ready')"#;
    let grants: &dyn Param = &grants;
    tx.execute(sql, &[grants]).await?;
    Ok(())
}

/// Tells each of these people once that a page of theirs changed.
pub fn tell(call: &Call, people: impl IntoIterator<Item = Option<String>>) {
    let people: HashSet<String> = people.into_iter().flatten().collect();
    call.services.signals.page_changed_for(people);
}

/// Has open copies of the page read again what each reader may see and change.
pub fn access_changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "collections");
}
