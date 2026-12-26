//! Where a connected memory service is kept: one of an account in a sealed row of `secrets`, with
//! its settings, and one of a Space in `space_memory_configs`, with its credentials sealed apart.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::{js, random, sealed};
use rakazo_db::Row;
use rakazo_db::query::{Isolation, Options, Queries, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::text::stored_json;
use rakazo_db::value::{Param, Timestamp};
use rakazo_memory::{Prepared, Provider, Values};
use serde::{Deserialize, Serialize};

use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

const OF_ACCOUNT: &str = "memory-provider-account";
const OF_SPACE: &str = "memory-provider";
/// The rows of an account, of which the newest counts.
const ROWS: &str = r#"FROM "secrets" WHERE "userId" = $1 AND "spaceId" IS NULL AND "organizationId" IS NULL AND "kind" = $2"#;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Isolated,
    Shared,
}

/// What the sealed row of an account holds.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sealed {
    provider: String,
    settings: Values,
    credentials: Values,
    default_memory_scope: Scope,
}

enum Credentials {
    Read(Values),
    /// What seals them, which only a change of the connection opens.
    Sealed(String),
}

/// A connection as it is saved.
pub struct Saved {
    pub provider: String,
    pub settings: Values,
    pub scope: String,
    /// The row that holds the credentials.
    pub secret: String,
    /// When it was last changed.
    pub at: Timestamp,
    credentials: Credentials,
}

/// The row of an account that opens but holds no connection.
pub struct Unread {
    pub secret: String,
    pub failure: Failure,
}

/// What a save takes the place of.
pub enum Changes {
    Any,
    /// Nothing may be connected.
    Nothing,
    /// The row that cannot be read, and no other.
    Unread(String),
    /// The connection that was read, and no later one.
    This {
        secret: String,
        at: Timestamp,
        /// Whether the credentials are the same, which keeps their row and the work bound to it.
        stays: bool,
    },
}

pub fn changed() -> Error {
    let message = "The memory provider was changed somewhere else. Reopen Memory to see it.";
    ClientError::new(Kind::Conflict, message).into()
}

fn version(secret: &str, at: Timestamp) -> String {
    sealed::digest(format!("{secret}:{}", at.iso()))
}

/// Refuses a change that was meant for another connection than the one there is.
pub fn check(expected: Option<&str>, saved: Option<&Saved>) -> Result<(), Error> {
    let own = saved.map(|saved| version(&saved.secret, saved.at));
    match expected {
        Some(expected) if own.as_deref() != Some(expected) => Err(changed()),
        _ => Ok(()),
    }
}

/// The texts in an object, or none in anything else.
fn texts(value: &serde_json::Value) -> Values {
    let fields = value.as_object().into_iter().flatten();
    let texts = fields.filter_map(|(name, value)| Some((name.clone(), value.as_str()?.into())));
    texts.collect()
}

fn known(scope: &str) -> Scope {
    match scope {
        "shared" => Scope::Shared,
        _ => Scope::Isolated,
    }
}

impl Saved {
    pub fn new(provider: &str, prepared: Prepared, scope: Option<&str>) -> Self {
        Self {
            provider: provider.into(),
            settings: prepared.settings,
            scope: scope.unwrap_or("isolated").into(),
            secret: String::new(),
            at: Timestamp(0),
            credentials: Credentials::Read(prepared.credentials),
        }
    }

    /// As apps show it.
    pub fn shown(&self) -> Value {
        let settings = self.settings.iter();
        let settings = settings.map(|(name, value)| (name.clone(), Value::from(value.as_str())));
        let settings: Object = settings.collect();
        let mut shown = Object::from_iter([
            ("provider", Value::from(self.provider.as_str())),
            ("settings", settings.into()),
            ("defaultMemoryScope", self.scope.as_str().into()),
            ("updatedAt", self.at.iso().into()),
            ("connectionVersion", version(&self.secret, self.at).into()),
        ]);
        if let Some(provider) = Provider::find(&self.provider) {
            shown.insert(
                "connectionLabel",
                Value::from(provider.label(&self.settings)),
            );
        }
        shown.into()
    }

    pub async fn credentials(&self, call: &Call) -> Result<Values, Failure> {
        let sealed = match &self.credentials {
            Credentials::Read(credentials) => return Ok(credentials.clone()),
            Credentials::Sealed(sealed) => sealed,
        };
        let opened = call.services.sealer.open(sealed, &self.secret).await?;
        let read = js::parse_json::<serde_json::Value>(&opened);
        let read = read.map(|value| texts(&value)).unwrap_or_default();
        if !read.is_empty() {
            return Ok(read);
        }
        // What was kept before every credential had a name.
        let unnamed = Provider::named(&self.provider)?.unnamed_credentials(&opened);
        unnamed.ok_or_else(|| {
            let provider = &self.provider;
            let message =
                format!("Stored credentials for memory provider \"{provider}\" are invalid.");
            Failure::new(message)
        })
    }
}

/// Whether the Space has a provider of its own.
pub async fn has_own(call: &Call) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "space_memory_configs" WHERE "spaceId" = $1"#;
    let row = call.db.first(sql, &[&call.actor.space_id]).await?;
    Ok(row.is_some())
}

/// Whether what is said in the Space is kept with a provider too: its own, or its owner's.
pub async fn serves(call: &Call) -> Result<bool, Error> {
    let system = call.services.db.system("find a Space's memory provider");
    let sql = r#"SELECT 1 WHERE EXISTS (SELECT 1 FROM "space_memory_configs" WHERE "spaceId" = $1)
        OR EXISTS (SELECT 1 FROM "secrets" AS secret JOIN "space_members" AS owner ON owner."userId" = secret."userId"
            WHERE owner."spaceId" = $1 AND owner."role" = 'owner' AND secret."kind" = $2)"#;
    let params: [&dyn Param; 2] = [&call.actor.space_id, &OF_ACCOUNT];
    Ok(system.first(sql, &params).await?.is_some())
}

/// The account's connection, or its row where that holds none.
pub async fn of_account(call: &Call) -> Result<Result<Option<Saved>, Unread>, Error> {
    let sql = format!(
        r#"SELECT "id", "ciphertext", "createdAt" {ROWS} ORDER BY "createdAt" DESC LIMIT 1"#
    );
    let params: [&dyn Param; 2] = [&call.actor.user_id, &OF_ACCOUNT];
    let Some(row) = call.db.first(&sql, &params).await? else {
        return Ok(Ok(None));
    };
    let secret: String = row.try_get(0)?;
    let opened = call.services.sealer.open(row.try_get(1)?, &secret).await?;
    Ok(match js::parse_json::<Sealed>(&opened) {
        Ok(read) => Ok(Some(Saved {
            provider: read.provider,
            settings: read.settings,
            scope: match read.default_memory_scope {
                Scope::Isolated => "isolated".into(),
                Scope::Shared => "shared".into(),
            },
            secret,
            at: row.try_get(2)?,
            credentials: Credentials::Read(read.credentials),
        })),
        Err(error) => Err(Unread {
            secret,
            failure: Failure::new("Invalid account memory provider data").caused_by(error.into()),
        }),
    })
}

const COLUMNS: &str = r#""provider", "settings", "defaultMemoryScope", "secretId", "updatedAt""#;

fn read(row: &Row, credentials: Credentials) -> Result<Saved, Error> {
    Ok(Saved {
        provider: row.try_get(0)?,
        settings: texts(&row.try_get(1)?),
        scope: row.try_get(2)?,
        secret: row.try_get(3)?,
        at: row.try_get(4)?,
        credentials,
    })
}

/// The Space's own connection.
pub async fn of_space(call: &Call) -> Result<Option<Saved>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS}, (SELECT "ciphertext" FROM "secrets" WHERE "id" = "secretId")
        FROM "space_memory_configs" WHERE "spaceId" = $1"#
    );
    let row = call.db.first(&sql, &[&call.actor.space_id]).await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let sealed: String = row.try_get(5)?;
    Ok(Some(read(&row, Credentials::Sealed(sealed))?))
}

async fn begin(call: &Call) -> Result<Transaction, Error> {
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    Ok(call.db.begin(options).await?)
}

/// The Space's own connection as a change finds it, without its credentials.
async fn found(call: &Call, tx: &Transaction) -> Result<Option<Saved>, Error> {
    let sql = format!(r#"SELECT {COLUMNS} FROM "space_memory_configs" WHERE "spaceId" = $1"#);
    let row = tx.first(&sql, &[&call.actor.space_id]).await?;
    let nothing = || Credentials::Read(Values::new());
    row.map(|row| read(&row, nothing())).transpose()
}

/// Never earlier than the last change, by which connections are told apart.
fn next(at: Timestamp) -> Timestamp {
    Timestamp(Timestamp::now().0.max(at.0 + 1))
}

/// Seals a text for a new row, and says which.
async fn seal(call: &Call, text: &str) -> Result<(String, String), Error> {
    let id = hex::encode(random::bytes::<12>()?);
    let sealed = call.services.sealer.seal(text, &id).await?;
    Ok((id, sealed))
}

/// Saves a connection of the Space.
pub async fn save_in_space(call: &Call, saved: Saved, changes: Changes) -> Result<Saved, Error> {
    let stays = matches!(changes, Changes::This { stays: true, .. });
    let sealed = match &saved.credentials {
        Credentials::Read(credentials) if !stays => {
            Some(seal(call, &js::json_text(credentials)).await?)
        }
        _ => None,
    };
    let sealed = sealed.as_ref();
    retry_conflicts(async || {
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let tx = begin(call).await?;
        let found = found(call, &tx).await?;
        let scope = match (&changes, &found) {
            (Changes::This { secret, at, .. }, found) => {
                let own = found.as_ref();
                let own = own.filter(|found| found.secret == *secret && found.at.0 == at.0);
                let own = own.ok_or_else(|| Refused::new("NOT_FOUND", 404, "Not Found"))?;
                own.scope.as_str()
            }
            (Changes::Nothing, Some(_)) => return Err(changed()),
            _ => saved.scope.as_str(),
        };
        let now = Timestamp::now();
        let secret = match (sealed, &changes) {
            (Some((id, sealed)), _) => {
                let sql = r#"INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
                    VALUES ($1, $2, $3, $4, $5, $6)"#;
                let params: [&dyn Param; 6] = [id, user, space, &OF_SPACE, sealed, &now];
                tx.execute(sql, &params).await?;
                id
            }
            (None, Changes::This { secret, .. }) => {
                let sql = r#"UPDATE "secrets" SET "userId" = $2 WHERE "id" = $1"#;
                tx.execute(sql, &[secret, user]).await?;
                secret
            }
            (None, _) => return Err(Failure::new("The credentials were not sealed").into()),
        };
        let settings = serde_json::to_value(&saved.settings).map_err(Failure::from)?;
        let settings = stored_json(&settings);
        let at = found.as_ref().map_or(now, |found| next(found.at));
        let sql = format!(
            r#"INSERT INTO "space_memory_configs"
                ("id", "spaceId", "userId", "provider", "settings", "secretId", "defaultMemoryScope", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT ("spaceId") DO UPDATE SET "userId" = excluded."userId", "provider" = excluded."provider",
                "settings" = excluded."settings", "secretId" = excluded."secretId",
                "defaultMemoryScope" = excluded."defaultMemoryScope", "updatedAt" = excluded."updatedAt"
            RETURNING {COLUMNS}"#
        );
        let id = row_id::create()?;
        let params: [&dyn Param; 9] = [
            &id, space, user, &saved.provider, &*settings, secret, &scope, &now, &at,
        ];
        let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
        let next = read(&row, Credentials::Read(Values::new()))?;
        if let Some(found) = found.filter(|found| found.secret != next.secret) {
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1"#;
            tx.execute(sql, &[&found.secret]).await?;
        }
        tx.commit().await?;
        Ok(next)
    })
    .await
}

/// Changes only the scope, or answers nothing where the Space has no provider of its own.
pub async fn set_scope_in_space(
    call: &Call,
    scope: &str,
    expected: Option<&str>,
) -> Result<Option<Saved>, Error> {
    retry_conflicts(async || {
        let tx = begin(call).await?;
        let found = found(call, &tx).await?;
        check(expected, found.as_ref())?;
        let Some(found) = found else {
            return Ok(None);
        };
        let sql = format!(
            r#"UPDATE "space_memory_configs" SET "defaultMemoryScope" = $2, "updatedAt" = $3
            WHERE "spaceId" = $1 RETURNING {COLUMNS}"#
        );
        let params: [&dyn Param; 3] = [&call.actor.space_id, &scope, &next(found.at)];
        let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
        let saved = read(&row, Credentials::Read(Values::new()))?;
        tx.commit().await?;
        Ok(Some(saved))
    })
    .await
}

pub async fn remove_from_space(call: &Call, expected: Option<&str>) -> Result<(), Error> {
    retry_conflicts(async || {
        let tx = begin(call).await?;
        let found = found(call, &tx).await?;
        check(expected, found.as_ref())?;
        if let Some(found) = found {
            let sql = r#"DELETE FROM "space_memory_configs" WHERE "spaceId" = $1"#;
            tx.execute(sql, &[&call.actor.space_id]).await?;
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1"#;
            tx.execute(sql, &[&found.secret]).await?;
        }
        tx.commit().await?;
        Ok(())
    })
    .await
}

/// The rows of the account, the newest first.
async fn rows(call: &Call, tx: &Transaction) -> Result<Vec<String>, Error> {
    let sql = format!(r#"SELECT "id" {ROWS} ORDER BY "createdAt" DESC"#);
    let params: [&dyn Param; 2] = [&call.actor.user_id, &OF_ACCOUNT];
    let rows = tx.rows(&sql, &params).await?;
    rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
}

const FORGET: &str = r#"DELETE FROM "secrets" WHERE "id" = ANY($1)"#;

/// Saves a connection of the account in a new row, and removes the ones before.
pub async fn save_in_account(call: &Call, saved: Saved, changes: Changes) -> Result<Saved, Error> {
    let sealed = Sealed {
        credentials: match saved.credentials {
            Credentials::Read(credentials) => credentials,
            Credentials::Sealed(_) => Values::new(),
        },
        default_memory_scope: known(&saved.scope),
        provider: saved.provider,
        settings: saved.settings,
    };
    let (id, text) = seal(call, &js::json_text(&sealed)).await?;
    let at = retry_conflicts(async || {
        let user = &call.actor.user_id;
        let tx = begin(call).await?;
        let rows = rows(call, &tx).await?;
        let expected = match &changes {
            Changes::Any => rows.first(),
            Changes::Nothing => None,
            Changes::Unread(secret) | Changes::This { secret, .. } => Some(secret),
        };
        if expected != rows.first() {
            return Err(changed());
        }
        let now = Timestamp::now();
        let sql = r#"INSERT INTO "secrets" ("id", "userId", "kind", "ciphertext", "createdAt") VALUES ($1, $2, $3, $4, $5)"#;
        let params: [&dyn Param; 5] = [&id, user, &OF_ACCOUNT, &text, &now];
        tx.execute(sql, &params).await?;
        tx.execute(FORGET, &[&rows]).await?;
        tx.commit().await?;
        Ok::<_, Error>(now)
    })
    .await?;
    Ok(Saved {
        provider: sealed.provider,
        settings: sealed.settings,
        scope: saved.scope,
        secret: id,
        at,
        credentials: Credentials::Read(sealed.credentials),
    })
}

/// Removes the account's connection, or only the one that was read where one was.
pub async fn remove_from_account(call: &Call, read: Option<String>) -> Result<(), Error> {
    retry_conflicts(async || {
        let tx = begin(call).await?;
        let rows = rows(call, &tx).await?;
        if read.is_some() && read.as_ref() != rows.first() {
            return Err(changed());
        }
        tx.execute(FORGET, &[&rows]).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}
