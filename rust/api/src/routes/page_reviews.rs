//! Pages shared with people by name or with a whole Space, and what they say about them. Mirrors
//! `apps/api/src/content/page-collaboration.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::json_text;
use rakazo_core::sealed::digest;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Row, row_id};

use super::{given, moment, text};
use crate::pages::sharing::require_outside;
use crate::pages::{
    Opened, SHARED, access_changed, can_be_revised, cancel_requests, images, reading, state, tell,
    writing,
};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 9] = procedures![
    "pageReviews/list" => list,
    "pageReviews/get" => get,
    "pageReviews/grants" => grants,
    "pageReviews/grant" => grant,
    "pageReviews/revoke" => revoke,
    "pageReviews/comments" => comments,
    "pageReviews/comment" => comment,
    "pageReviews/resolve" => resolve,
    "pageReviews/saveState" => save_state,
];

const LISTED: usize = 40;
const GRANTS_MAX: i64 = 50;
const COMMENTS_AN_HOUR: i64 = 30;
const HOUR: i64 = 60 * 60 * 1000;
/// Longer than the model calls and the queue's retries of a revision take.
const REVISION: i64 = 30 * 60 * 1000;

fn conflict(message: &str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

/// A page of a list: what fits, and the id it goes on after.
fn listed(mut items: Vec<Object>) -> Value {
    let more = items.len() > LISTED;
    items.truncate(LISTED);
    let last = items.last().filter(|_| more);
    let next = last.and_then(|item| item.get("id")).cloned();
    let page: Object = [
        ("items", Value::from(items)),
        ("nextCursor", next.unwrap_or(Value::Null)),
    ]
    .into_iter()
    .collect();
    page.into()
}

/// Pages others shared with this account.
async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let db = call
        .services
        .db
        .system("list pages granted to this account");
    let sql = format!(
        r#"SELECT page."id", page."title" FROM "pages" AS page
        WHERE {SHARED} AND page."userId" <> $2 AND ($1::text IS NULL OR page."id" < $1)
        ORDER BY page."id" DESC LIMIT 41"#
    );
    let cursor = input.at("cursor").as_str().filter(|it| !it.is_empty());
    let rows = db.rows(&sql, &[&cursor, &call.actor.user_id]).await?;
    let pages = rows.iter().map(|row| {
        let page = [("id", text(row, 0)?), ("title", text(row, 1)?)];
        Ok(page.into_iter().collect())
    });
    Ok(listed(pages.collect::<Result<_, Error>>()?))
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    let services = &call.services;
    let id = given(&input, "pageId");
    let (tx, page) = reading(&call, id, false).await?;
    let current = f64::from(page.version);
    let version = input.at("version").as_number().unwrap_or(current);
    if version < f64::from(page.since()) {
        return Err(Error::Missing);
    }
    #[allow(clippy::cast_possible_truncation)]
    let wanted = version as i32;
    let sql = r#"SELECT "id", "title", "code", "images" FROM "page_versions"
        WHERE "pageId" = $1 AND "version" = $2"#;
    let row = tx.first(sql, &[&id, &wanted]).await?;
    let row = row.ok_or(Error::Missing)?;
    let latest = wanted == page.version;
    // A request to its bot is held to a grant by name, which a reader with the Space lacks.
    let named = page
        .given
        .as_ref()
        .is_none_or(|given| given.grant.is_some());
    let shown = images(services, row.try_get(0)?, row.try_get(3)?);
    let mut review: Object = [
        ("id", id.into()),
        (
            "title",
            if latest {
                page.title.as_str().into()
            } else {
                text(&row, 1)?
            },
        ),
        ("code", text(&row, 2)?),
        ("images", shown.unwrap_or_else(|| Object::new().into())),
        ("currentVersion", page.version.into()),
        ("version", version.into()),
        ("owner", page.is_owner().into()),
        (
            "canRequestRevision",
            (named && can_be_revised(&tx, id).await?).into(),
        ),
    ]
    .into_iter()
    .collect();
    if latest {
        let values = state::read(services, &tx, id, &call.actor.user_id).await?;
        review.insert("readerState", values);
    }
    tx.commit().await?;
    Ok(review.into())
}

fn level(access: &str) -> &'static str {
    if access == "edit" { "edit" } else { "view" }
}

fn shown_grant(id: String, email: &str, access: &str) -> Object {
    let grant = [
        ("id", id.as_str()),
        ("email", email),
        ("access", level(access)),
    ];
    grant.into_iter().collect()
}

async fn grants(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "pageId");
    let (tx, page) = reading(&call, id, true).await?;
    let sql = r#"SELECT "id", "recipientEmail", "access" FROM "page_grants"
        WHERE "pageId" = $1 AND $2 ORDER BY "recipientEmail""#;
    let rows = tx.rows(sql, &[&id, &page.for_people]).await?;
    tx.commit().await?;
    let grants = rows.iter().map(|row| {
        let (email, access): (String, String) = (row.try_get(1)?, row.try_get(2)?);
        Ok(shown_grant(row.try_get(0)?, &email, &access))
    });
    Ok(grants.collect::<Result<Vec<_>, Error>>()?.into())
}

/// What an address was given before.
struct Known {
    id: String,
    /// Whether it ever named an account.
    bound: bool,
    user_id: Option<String>,
    first_version: i32,
}

async fn known(tx: &Transaction, page: &str, email: &str) -> Result<Option<Known>, Error> {
    let sql = r#"SELECT "id", "bound", "userId", "firstVersion" FROM "page_grants"
        WHERE "pageId" = $1 AND "recipientEmail" = $2"#;
    let Some(row) = tx.first(sql, &[&page, &email]).await? else {
        return Ok(None);
    };
    Ok(Some(Known {
        id: row.try_get(0)?,
        bound: row.try_get(1)?,
        user_id: row.try_get(2)?,
        first_version: row.try_get(3)?,
    }))
}

/// The accounts that proved this address and are in use. The address is compared as it is: in a
/// pattern its `_` would stand for any character, and the page would open for someone else.
async fn recipients(tx: &Transaction, email: &str) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT "id" FROM "user" WHERE lower("email") = $1
        AND "deactivatedAt" IS NULL AND "emailVerified" LIMIT 2"#;
    let rows = tx.rows(sql, &[&email]).await?;
    let ids = rows.iter().map(|row| row.try_get(0));
    Ok(ids.collect::<Result<_, _>>()?)
}

async fn grant(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "pageId");
    let email = given(&input, "email").to_lowercase();
    let (tx, page) = writing(&call, id, true).await?;
    if !page.for_people {
        return Err(conflict("Choose Specific people before adding someone"));
    }
    let existing = known(&tx, id, &email).await?;
    if existing.is_none() {
        let sql = r#"SELECT count(*) FROM "page_grants" WHERE "pageId" = $1"#;
        let count = tx.first(sql, &[&id]).await?;
        if count.map_or(Ok(0), |row| row.try_get(0))? >= GRANTS_MAX {
            return Err(conflict("This page has reached its sharing limit"));
        }
    }
    let people = recipients(&tx, &email).await?;
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let insider = match people.first() {
        Some(person) => tx.first(sql, &[&page.space_id, person]).await?.is_some(),
        None => false,
    };
    if !insider {
        require_outside(&call.services, &tx, &page).await?;
    }
    let bound = existing.as_ref().filter(|known| known.bound);
    let held = bound.and_then(|known| Some((known.user_id.clone()?, known.first_version)));
    // The owner sees only the address they entered, even when it names no reviewer.
    let found = match people.as_slice() {
        [person] if *person != call.actor.user_id => Some(person.clone()),
        _ => None,
    };
    let (user, first_version) = match held {
        Some((user, version)) => (Some(user), version),
        None => {
            // Adding the address again can name a new account, but the old one's drafts stay void.
            if let (Some(known), Some(_)) = (bound, &found) {
                cancel_requests(&tx, std::slice::from_ref(&known.id)).await?;
            }
            (found, page.version)
        }
    };
    let ever_bound = bound.is_some() || user.is_some();
    let access = input.at("access").as_str();
    let sql = r#"INSERT INTO "page_grants"
            ("id", "pageId", "recipientEmail", "userId", "bound", "firstVersion", "access")
        VALUES ($1, $2, $3, $4, $5, $6, COALESCE($7, 'view'))
        ON CONFLICT ("pageId", "recipientEmail") DO UPDATE SET "userId" = EXCLUDED."userId",
            "bound" = EXCLUDED."bound", "firstVersion" = EXCLUDED."firstVersion",
            "access" = COALESCE($7, "page_grants"."access")
        RETURNING "id", "access""#;
    let new = row_id::create()?;
    let params: [&dyn Param; 7] = [
        &new,
        &id,
        &email,
        &user,
        &ever_bound,
        &first_version,
        &access,
    ];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    tx.commit().await?;
    tell(&call, [Some(call.actor.user_id.clone()), user]);
    access_changed(&call);
    let access: String = row.try_get(1)?;
    Ok(shown_grant(row.try_get(0)?, &email, &access).into())
}

async fn revoke(call: Call, input: Value) -> Result<Value, Error> {
    let (page, grant) = (given(&input, "pageId"), given(&input, "grantId"));
    let (tx, _) = writing(&call, page, true).await?;
    let sql = r#"DELETE FROM "page_grants" WHERE "id" = $1 AND "pageId" = $2 RETURNING "userId""#;
    let mut told = vec![Some(call.actor.user_id.clone())];
    if let Some(row) = tx.first(sql, &[&grant, &page]).await? {
        cancel_requests(&tx, &[grant.to_owned()]).await?;
        told.push(row.try_get(0)?);
    }
    tx.commit().await?;
    tell(&call, told);
    access_changed(&call);
    Ok(super::ok())
}

fn shown_comment(row: &Row, reader: &str) -> Result<Object, Error> {
    let author: Option<String> = row.try_get(1)?;
    let occurrence: Option<i32> = row.try_get(4)?;
    let revision = match row.try_get::<_, Option<String>>(9)? {
        None => Value::Null,
        Some(id) => {
            let status: String = row.try_get(10)?;
            let waiting = status == "pending" || status == "ready";
            let status = if waiting && row.try_get(12)? {
                "cancelled".to_owned()
            } else if status == "pending" && row.try_get(13)? {
                "failed".to_owned()
            } else {
                status
            };
            let version: Option<i32> = row.try_get(11)?;
            let revision: Object = [
                ("id", Value::from(id)),
                ("status", status.into()),
                ("resultVersion", version.into()),
            ]
            .into_iter()
            .collect();
            revision.into()
        }
    };
    let comment = [
        ("id", text(row, 0)?),
        ("author", text(row, 8)?),
        ("mine", (author.as_deref() == Some(reader)).into()),
        ("version", row.try_get::<_, i32>(2)?.into()),
        ("section", text(row, 3)?),
        (
            "sectionOccurrence",
            occurrence.map_or(Value::Undefined, Value::from),
        ),
        ("body", text(row, 5)?),
        ("createdAt", moment(row, 6)?),
        ("resolvedAt", moment(row, 7)?),
        ("revision", revision),
    ];
    Ok(comment.into_iter().collect())
}

async fn comments(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "pageId");
    let (tx, page) = reading(&call, id, false).await?;
    let mut after: (Option<Timestamp>, Option<&str>) = (None, None);
    if let Some(cursor) = input.at("cursor").as_str().filter(|it| !it.is_empty()) {
        let sql = r#"SELECT "createdAt" FROM "page_comments"
            WHERE "id" = $1 AND "pageId" = $2 AND "version" >= $3"#;
        let row = tx.first(sql, &[&cursor, &id, &page.since()]).await?;
        after = (row.ok_or(Error::Missing)?.try_get(0)?, Some(cursor));
    }
    // The last request of each comment. One held to a grant that is gone is void, and one that
    // waits longer than its job can take has failed.
    let sql = r#"SELECT comment."id", comment."authorId", comment."version", comment."section",
            comment."sectionOccurrence", comment."body", comment."createdAt", comment."resolvedAt",
            author."name", request."id", request."status", request."resultVersion",
            request."grantId" IS NOT NULL AND NOT EXISTS (SELECT 1 FROM "page_grants" AS access
                JOIN "user" AS person ON person."id" = access."userId"
                WHERE access."id" = request."grantId" AND access."pageId" = $1
                    AND person."deactivatedAt" IS NULL AND person."emailVerified"),
            request."createdAt" < $5
        FROM "page_comments" AS comment
        LEFT JOIN "user" AS author ON author."id" = comment."authorId"
        LEFT JOIN LATERAL (SELECT * FROM "page_revision_requests"
            WHERE "commentId" = comment."id" ORDER BY "createdAt" DESC LIMIT 1) AS request ON true
        WHERE comment."pageId" = $1 AND comment."version" >= $2
            AND ($3::timestamp IS NULL OR comment."createdAt" < $3
                OR comment."createdAt" = $3 AND comment."id" < $4)
        ORDER BY comment."createdAt" DESC, comment."id" DESC LIMIT 41"#;
    let late = Timestamp(Timestamp::now().0 - REVISION);
    let params: [&dyn Param; 5] = [&id, &page.since(), &after.0, &after.1, &late];
    let rows = tx.rows(sql, &params).await?;
    tx.commit().await?;
    let shown = rows
        .iter()
        .map(|row| shown_comment(row, &call.actor.user_id));
    Ok(listed(shown.collect::<Result<_, _>>()?))
}

/// Whether this comment is new. Refuses one under the same submission that says something else.
async fn is_new(tx: &Transaction, id: &str, input: &Value) -> Result<bool, Error> {
    let sql = r#"SELECT "version", "section", "sectionOccurrence", "body" FROM "page_comments" WHERE "id" = $1"#;
    let Some(row) = tx.first(sql, &[&id]).await? else {
        return Ok(true);
    };
    let version: i32 = row.try_get(0)?;
    let occurrence: Option<i32> = row.try_get(2)?;
    let same = input.at("version").as_number() == Some(f64::from(version))
        && input.at("section").as_str() == Some(row.try_get(1)?)
        && input.at("sectionOccurrence").as_number() == occurrence.map(f64::from)
        && input.at("body").as_str() == Some(row.try_get(3)?);
    if same {
        Ok(false)
    } else {
        Err(conflict("This review comment was already posted"))
    }
}

/// Readers can only say so much an hour of a page that is not theirs.
async fn require_quiet(tx: &Transaction, page: &Opened, author: &str) -> Result<(), Error> {
    let sql = r#"SELECT count(*) FROM "page_comments"
        WHERE "pageId" = $1 AND "authorId" = $2 AND "createdAt" >= $3"#;
    let since = Timestamp(Timestamp::now().0 - HOUR);
    let count = tx.first(sql, &[&page.id, &author, &since]).await?;
    if count.map_or(Ok(0), |row| row.try_get(0))? >= COMMENTS_AN_HOUR {
        let message = "You've posted too many comments on this page. Try again later.";
        return Err(ClientError::new(Kind::TooManyRequests, message).into());
    }
    Ok(())
}

async fn comment(call: Call, input: Value) -> Result<Value, Error> {
    let author = &call.actor.user_id;
    let page_id = given(&input, "pageId");
    // The same submission is the same comment, however often it arrives.
    let id = digest(&json_text(&[
        page_id,
        author,
        given(&input, "submissionId"),
    ]));
    let (tx, page) = writing(&call, page_id, false).await?;
    if is_new(&tx, &id, &input).await? {
        if input.at("version").as_number() != Some(f64::from(page.version)) {
            return Err(conflict("The page has a newer revision"));
        }
        if !page.is_owner() {
            require_quiet(&tx, &page, author).await?;
        }
        #[allow(clippy::cast_possible_truncation)]
        let occurrence = input
            .at("sectionOccurrence")
            .as_number()
            .map(|it| it as i32);
        let sql = r#"INSERT INTO "page_comments"
                ("id", "pageId", "authorId", "version", "section", "sectionOccurrence", "body", "createdAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#;
        let params: [&dyn Param; 8] = [
            &id,
            &page_id,
            author,
            &page.version,
            &given(&input, "section"),
            &occurrence,
            &given(&input, "body"),
            &Timestamp::now(),
        ];
        tx.execute(sql, &params).await?;
        tx.commit().await?;
        call.services.signals.page_changed(page_id);
    }
    let added: Object = [("id", id)].into_iter().collect();
    Ok(added.into())
}

async fn resolve(call: Call, input: Value) -> Result<Value, Error> {
    let (page_id, id) = (given(&input, "pageId"), given(&input, "commentId"));
    let resolved = input.at("resolved").is_truthy();
    let (tx, page) = writing(&call, page_id, false).await?;
    let sql = r#"SELECT "resolvedAt" IS NOT NULL FROM "page_comments"
        WHERE "id" = $1 AND "pageId" = $2 AND "version" >= $3 AND ($4 OR "authorId" = $5)"#;
    let params: [&dyn Param; 5] = [
        &id,
        &page_id,
        &page.since(),
        &page.is_owner(),
        &call.actor.user_id,
    ];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    if row.try_get::<_, bool>(0)? != resolved {
        let sql = r#"UPDATE "page_comments" SET "resolvedAt" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&id, &resolved.then(Timestamp::now)])
            .await?;
        if resolved {
            let sql = r#"UPDATE "page_revision_requests"
                SET "status" = 'cancelled', "draftSource" = NULL, "draftCode" = NULL
                WHERE "commentId" = $1 AND "status" IN ('pending', 'ready')"#;
            tx.execute(sql, &[&id]).await?;
        }
    }
    tx.commit().await?;
    call.services.signals.page_changed(page_id);
    Ok(super::ok())
}

async fn save_state(call: Call, input: Value) -> Result<Value, Error> {
    let services = &call.services;
    let id = given(&input, "pageId");
    let (tx, page) = writing(&call, id, false).await?;
    services.db.vault().load_keys(&page.space_id).await;
    if let Some(values) = input.at("values").as_object() {
        let reader = &call.actor.user_id;
        state::save(services, &tx, id, &page.space_id, reader, values).await?;
    }
    tx.commit().await?;
    Ok(super::ok())
}
