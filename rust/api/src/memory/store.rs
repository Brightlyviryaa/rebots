//! Memory documents and their history. Bot and Space memory is every member's; a member's memory
//! with a private bot is read only for them. Mirrors `packages/memory/src/index.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::Row;
use rakazo_db::content::models::{
    MEMBER_MEMORY_DOCUMENT, MEMBER_MEMORY_REVISION, MEMORY_DOCUMENT, MEMORY_REVISION, Model,
};
use rakazo_db::content::{Content, RowRef, Vault, Write};
use rakazo_db::query::{Isolation, Options, Queries, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::{INDEX, Scope};
use crate::bots;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What a save that lost to another one tells its author.
pub const CONFLICT: &str =
    "Shared memory changed since it was read. Read the latest version and save again.";

const SHARED: &str = r#""id", "scope", "botId", "path", "content", "revision", "updatedAt", "userId" FROM "memory_documents""#;
const MEMBER: &str = r#""id", 'member'::text, "botId", "path", "content", "revision", "updatedAt", "botId" FROM "member_memory_documents""#;

pub struct Document {
    pub id: String,
    pub scope: Scope,
    pub bot_id: Option<String>,
    pub path: String,
    pub content: String,
    pub revision: i32,
    pub updated_at: Timestamp,
    /// The value its content is sealed for.
    owner: String,
}

impl Document {
    pub fn shown(self) -> Value {
        let shown: Object = [
            ("id", Value::from(self.id)),
            ("scope", self.scope.name().into()),
            ("botId", self.bot_id.into()),
            ("path", self.path.into()),
            ("content", self.content.into()),
            ("revision", self.revision.into()),
            ("updatedAt", self.updated_at.iso().into()),
        ]
        .into_iter()
        .collect();
        shown.into()
    }
}

fn models(scope: Scope) -> (&'static Model, &'static Model) {
    match scope {
        Scope::Member => (&MEMBER_MEMORY_DOCUMENT, &MEMBER_MEMORY_REVISION),
        _ => (&MEMORY_DOCUMENT, &MEMORY_REVISION),
    }
}

async fn opened(call: &Call, row: &Row) -> Result<Document, Error> {
    let mut document = Document {
        id: row.try_get(0)?,
        scope: Scope::of(row.try_get::<_, &str>(1)?),
        bot_id: row.try_get(2)?,
        path: row.try_get(3)?,
        content: row.try_get(4)?,
        revision: row.try_get(5)?,
        updated_at: row.try_get(6)?,
        owner: row.try_get(7)?,
    };
    let sealed = std::mem::take(&mut document.content);
    document.content = open(call, &document, sealed).await?;
    Ok(document)
}

async fn open(call: &Call, document: &Document, content: String) -> Result<String, Error> {
    let at = RowRef {
        id: &document.id,
        owner: &document.owner,
        space_id: Some(&call.actor.space_id),
    };
    let vault = call.services.db.vault();
    let model = models(document.scope).0;
    Ok(vault.open_text(model, &at, "content", content).await?)
}

async fn read(call: &Call, sql: &str, params: &[&dyn Param]) -> Result<Vec<Document>, Error> {
    let rows = call.db.rows(sql, params).await?;
    let mut documents = Vec::with_capacity(rows.len());
    for row in &rows {
        documents.push(opened(call, row).await?);
    }
    Ok(documents)
}

/// The Space's documents that match. The first parameter is the Space.
pub async fn shared(
    call: &Call,
    matching: &str,
    params: &[&dyn Param],
) -> Result<Vec<Document>, Error> {
    let mut all: Vec<&dyn Param> = vec![&call.actor.space_id];
    all.extend(params);
    read(
        call,
        &format!(r#"SELECT {SHARED} AS doc WHERE "spaceId" = $1 {matching}"#),
        &all,
    )
    .await
}

/// The member's own documents with a private bot, the newest first.
pub async fn of_member(call: &Call, bot_id: &str) -> Result<Vec<Document>, Error> {
    let sql = format!(
        r#"SELECT {MEMBER} WHERE "spaceId" = $1 AND "memberUserId" = $2 AND "botId" = $3
        ORDER BY "updatedAt" DESC, "path""#
    );
    read(
        call,
        &sql,
        &[&call.actor.space_id, &call.actor.user_id, &bot_id],
    )
    .await
}

/// One of the member's own documents.
pub async fn member_document(call: &Call, id: &str) -> Result<Option<Document>, Error> {
    let sql =
        format!(r#"SELECT {MEMBER} WHERE "spaceId" = $1 AND "memberUserId" = $2 AND "id" = $3"#);
    let found = read(
        call,
        &sql,
        &[&call.actor.space_id, &call.actor.user_id, &id],
    )
    .await?;
    Ok(found.into_iter().next())
}

pub struct Save<'a> {
    pub scope: Scope,
    pub bot_id: Option<&'a str>,
    pub path: &'a str,
    pub content: &'a str,
    /// The revision it was written from; 0 for a document that must not exist yet.
    pub expected: Option<i64>,
}

/// Replaces a document and adds the new text to its history, or answers nothing when it changed
/// since it was read. A person who may not change the bot is refused.
pub async fn save(call: &Call, save: &Save<'_>) -> Result<Option<Document>, Error> {
    call.services
        .db
        .vault()
        .load_keys(&call.actor.space_id)
        .await;
    retry_conflicts(|| save_once(call, save)).await
}

async fn save_once(call: &Call, save: &Save<'_>) -> Result<Option<Document>, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    let tx = call.db.begin(options).await?;
    if let (Scope::Bot, Some(bot)) = (save.scope, save.bot_id) {
        bots::changeable(&tx, &call.actor, bot).await?;
    }
    let member = save.scope == Scope::Member;
    let scope = save.scope.name();
    let found = if member {
        let sql = r#"SELECT "id", "revision", "botId" FROM "member_memory_documents"
            WHERE "spaceId" = $1 AND "memberUserId" = $2 AND "botId" = $3 AND "path" = $4"#;
        tx.first(sql, &[space, user, &save.bot_id, &save.path])
            .await?
    } else {
        let sql = r#"SELECT "id", "revision", "userId" FROM "memory_documents"
            WHERE "spaceId" = $1 AND "scope" = $2 AND "botId" IS NOT DISTINCT FROM $3 AND "path" = $4"#;
        tx.first(sql, &[space, &scope, &save.bot_id, &save.path])
            .await?
    };
    let live: i32 = found.as_ref().map_or(Ok(0), |row| row.try_get(1))?;
    if save
        .expected
        .is_some_and(|expected| expected != i64::from(live))
    {
        return Ok(None);
    }
    let id = match &found {
        Some(row) => row.try_get(0)?,
        None => row_id::create()?,
    };
    let owner = match (&found, save.bot_id) {
        (Some(row), _) => row.try_get(2)?,
        (None, Some(bot)) if member => bot.to_owned(),
        _ => user.clone(),
    };
    let (document, history) = models(save.scope);
    let vault = call.services.db.vault();
    let at = RowRef {
        id: &id,
        owner: &owner,
        space_id: Some(space),
    };
    let write = if found.is_some() {
        Write::Update
    } else {
        Write::Create
    };
    let content = sealed(vault, document, &at, write, save.content).await?;
    let now = Timestamp::now();
    let revision = live + 1;
    let row = match (found.is_some(), member) {
        (true, _) => {
            let sql = format!(
                r#"UPDATE "{}" SET "content" = $2, "revision" = $3, "updatedAt" = $4 WHERE "id" = $1 RETURNING "content""#,
                if member {
                    "member_memory_documents"
                } else {
                    "memory_documents"
                },
            );
            tx.first(&sql, &[&id, &content, &revision, &now]).await?
        }
        (false, true) => {
            let sql = r#"INSERT INTO "member_memory_documents"
                ("id", "spaceId", "botId", "memberUserId", "path", "content", "createdAt", "updatedAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7, $7) RETURNING "content""#;
            tx.first(
                sql,
                &[&id, space, &save.bot_id, user, &save.path, &content, &now],
            )
            .await?
        }
        (false, false) => {
            let sql = r#"INSERT INTO "memory_documents"
                ("id", "spaceId", "userId", "botId", "scope", "path", "content", "createdAt", "updatedAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) RETURNING "content""#;
            tx.first(
                sql,
                &[
                    &id,
                    space,
                    user,
                    &save.bot_id,
                    &scope,
                    &save.path,
                    &content,
                    &now,
                ],
            )
            .await?
        }
    };
    let stored: String = row.ok_or(Error::Missing)?.try_get(0)?;
    let entry = Entry {
        document: &id,
        revision,
        content: save.content,
    };
    entry.insert(vault, &tx, space, history).await?;
    tx.commit().await?;
    let mut saved = Document {
        id,
        scope: save.scope,
        bot_id: save.bot_id.map(str::to_owned),
        path: save.path.to_owned(),
        content: String::new(),
        revision,
        updated_at: now,
        owner,
    };
    saved.content = open(call, &saved, stored).await?;
    Ok(Some(saved))
}

async fn sealed(
    vault: &Vault,
    model: &Model,
    at: &RowRef<'_>,
    write: Write,
    text: &str,
) -> Result<Content, Failure> {
    let given = [("content", Content::Text(text.to_owned()))];
    let sealed = vault.seal(model, at, write, &given).await?;
    let missing = || Failure::new("The memory was not sealed");
    sealed.values.into_iter().next().ok_or_else(missing)
}

/// What a document said at one time.
struct Entry<'a> {
    document: &'a str,
    revision: i32,
    content: &'a str,
}

impl Entry<'_> {
    async fn insert(
        &self,
        vault: &Vault,
        tx: &Transaction,
        space: &str,
        history: &Model,
    ) -> Result<(), Error> {
        let id = row_id::create()?;
        let at = RowRef {
            id: &id,
            owner: self.document,
            space_id: Some(space),
        };
        let content = sealed(vault, history, &at, Write::Create, self.content).await?;
        let sql = format!(
            r#"INSERT INTO "{}" ("id", "documentId", "revision", "content", "createdAt") VALUES ($1, $2, $3, $4, $5)"#,
            history.source.table
        );
        let now = Timestamp::now();
        let params: [&dyn Param; 5] = [&id, &self.document, &self.revision, &content, &now];
        tx.execute(&sql, &params).await?;
        Ok(())
    }
}

/// A document that comes with a new bot, as one of its own or for the Space.
pub struct Brought<'a> {
    pub bot: Option<&'a str>,
    pub path: &'a str,
    pub content: &'a str,
    /// Bots read the newest first, as far as they get.
    pub at: Timestamp,
}

/// Adds the document with its history. The index that every bot starts with gets its text.
pub async fn bring(call: &Call, tx: &Transaction, brought: &Brought<'_>) -> Result<(), Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let Brought {
        bot,
        path,
        content,
        at: now,
    } = brought;
    let vault = call.services.db.vault();
    let sql = r#"SELECT "id", "revision" FROM "memory_documents" WHERE "spaceId" = $1 AND "userId" = $2
        AND "scope" = 'bot' AND "botId" = $3 AND "path" = $4"#;
    let started = match bot {
        Some(bot) if *path == INDEX => tx.first(sql, &[space, user, bot, path]).await?,
        _ => None,
    };
    let (id, revision, write) = match &started {
        Some(row) => (row.try_get(0)?, row.try_get(1)?, Write::Update),
        None => (row_id::create()?, 1, Write::Create),
    };
    let at = RowRef {
        id: &id,
        owner: user,
        space_id: Some(space),
    };
    let text = sealed(vault, &MEMORY_DOCUMENT, &at, write, content).await?;
    if started.is_some() {
        let sql =
            r#"UPDATE "memory_documents" SET "content" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
        tx.execute(sql, &[&id, &text, now]).await?;
    } else {
        let sql = r#"INSERT INTO "memory_documents"
            ("id", "spaceId", "userId", "botId", "scope", "path", "content", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#;
        let scope = if bot.is_some() { "bot" } else { "user" };
        let params: [&dyn Param; 8] = [&id, space, user, bot, &scope, path, &text, now];
        tx.execute(sql, &params).await?;
    }
    let entry = Entry {
        document: &id,
        revision,
        content,
    };
    entry.insert(vault, tx, space, &MEMORY_REVISION).await
}

/// Starts the memory of a new Space, or of a new bot in it.
pub async fn start(
    vault: &Vault,
    tx: &Transaction,
    space: &str,
    user: &str,
    bot: Option<&str>,
    content: &str,
) -> Result<(), Error> {
    let id = row_id::create()?;
    let at = RowRef {
        id: &id,
        owner: user,
        space_id: Some(space),
    };
    let content = sealed(vault, &MEMORY_DOCUMENT, &at, Write::Create, content).await?;
    let scope = if bot.is_some() { "bot" } else { "user" };
    let sql = r#"INSERT INTO "memory_documents"
        ("id", "spaceId", "userId", "botId", "scope", "path", "content", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)"#;
    let now = Timestamp::now();
    let params: [&dyn Param; 8] = [&id, &space, &user, &bot, &scope, &INDEX, &content, &now];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Deletes a document and its history, unless the person may not change its bot.
pub async fn remove(call: &Call, document: &Document) -> Result<(), Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let Document {
        id, bot_id, path, ..
    } = document;
    if document.scope == Scope::Member {
        let sql = r#"DELETE FROM "member_memory_documents"
            WHERE "id" = $1 AND "spaceId" = $2 AND "botId" = $3 AND "memberUserId" = $4 AND "path" = $5"#;
        call.db
            .execute(sql, &[id, space, bot_id, user, path])
            .await?;
        return Ok(());
    }
    let sql = r#"DELETE FROM "memory_documents"
        WHERE "id" = $1 AND "spaceId" = $2 AND "scope" = $3 AND "botId" IS NOT DISTINCT FROM $4 AND "path" = $5"#;
    let tx = call.db.begin(Options::default()).await?;
    if let (Scope::Bot, Some(bot)) = (document.scope, bot_id) {
        bots::changeable(&tx, &call.actor, bot).await?;
    }
    let scope = document.scope.name();
    tx.execute(sql, &[id, space, &scope, bot_id, path]).await?;
    tx.commit().await?;
    Ok(())
}
