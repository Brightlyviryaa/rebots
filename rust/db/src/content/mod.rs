//! User content, encrypted where it is stored. Mirrors `encryption/content-encryption.ts`.
//!
//! TypeScript hooks this into every Prisma call. Here the statements are written by hand, so the
//! code around a statement seals what it writes to the columns in `models` and opens what it reads
//! from them. Plaintext rows from before encryption read unchanged.

pub mod artifact;
pub mod crypto;
pub mod history_text;
pub mod keys;
pub mod models;
pub mod provider;
pub mod search;

use std::sync::Arc;
use std::time::Duration;

use bytes::BytesMut;
use postgres_types::{IsNull, Type};
use rakazo_core::failure::Failure;
use rakazo_core::logging::Logger;
use serde_json::Value;

use crypto::{DataKey, Location, decryption_failure};
use keys::{KeyRing, RowContext};
use models::{Model, OUTBOUND_SCOPE, Search, SpaceFrom};
use search::Domain;

use crate::value::{Column, Param};

/// Longer than the longest transaction that seals rows may stay open, its wait for locks included.
const KEYS_OUTLAST_TRANSACTION: Duration = Duration::from_secs(30);

/// A row holding content: what its ciphertext is bound to.
#[derive(Clone, Copy)]
pub struct RowRef<'a> {
    pub id: &'a str,
    /// The value of the model's owner column.
    pub owner: &'a str,
    /// The row's own `spaceId`. Leave it out where the row has none; its parent's is looked up.
    pub space_id: Option<&'a str>,
}

impl<'a> RowRef<'a> {
    /// A row that is already stored, from `KeyRing::row_context`.
    pub fn stored(id: &'a str, context: &'a RowContext) -> Self {
        Self {
            id,
            owner: &context.owner,
            space_id: Some(&context.space_id),
        }
    }
}

/// One value of a content column.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    Json(Value),
}

impl Param for Content {
    fn kind(&self) -> Type {
        match self {
            Self::Text(_) => String::KIND,
            Self::Json(_) => Value::KIND,
        }
    }

    fn encode(
        &self,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self {
            Self::Text(text) => text.write(out),
            Self::Json(value) => value.write(out),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Create,
    Update,
}

/// What to store in place of the values given, in the same order.
#[derive(Debug, PartialEq)]
pub struct Stored {
    pub values: Vec<Content>,
    /// What to write to `searchTokens`. Without it the column is not written.
    pub search_tokens: Option<Vec<i32>>,
}

/// The owner a queued message is bound to: its idempotency key, kind, identity and thread.
pub fn outbound_owner(
    idempotency_key: &str,
    kind: &str,
    identity_id: Option<&str>,
    thread_id: Option<&str>,
) -> String {
    serde_json::json!([idempotency_key, kind, identity_id, thread_id]).to_string()
}

#[derive(Clone)]
pub struct Vault {
    ring: KeyRing,
    log: Logger,
    /// The key of a Space whose creation has not committed.
    initial: Option<Arc<DataKey>>,
}

fn strings_in<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings_in(item, out)),
        Value::Object(fields) => fields.values().for_each(|item| strings_in(item, out)),
        _ => {}
    }
}

/// Text that merely looks like ciphertext (an email subject, say) would later be read as a value
/// under a key that does not exist and fail every read of its row, so a zero-width space keeps it
/// plain.
fn inert(value: &Content) -> Content {
    match value {
        Content::Text(text) if crypto::key_id(text).is_some() => {
            Content::Text(format!("\u{200b}{text}"))
        }
        other => other.clone(),
    }
}

impl Vault {
    pub(crate) fn new(ring: KeyRing, log: Logger) -> Self {
        Self {
            ring,
            log,
            initial: None,
        }
    }

    pub fn ring(&self) -> &KeyRing {
        &self.ring
    }

    /// Seals the first rows of a Space in the transaction that creates it, with the key from
    /// `KeyRing::initial`.
    pub fn with_initial(&self, key: Arc<DataKey>) -> Self {
        Self {
            initial: Some(key),
            ..self.clone()
        }
    }

    /// Loads a Space's keys before a transaction seals its rows, so the transaction does not wait
    /// for the key store or the key manager. A failure changes nothing: the transaction makes its
    /// own checks first and meets it only where it seals.
    pub async fn load_keys(&self, space_id: &str) {
        if self.ring.encrypts() {
            let load = self.ring.preload(space_id, KEYS_OUTLAST_TRANSACTION);
            self.log
                .best_effort("load a Space's content keys", load)
                .await;
        }
    }

    async fn space_of(&self, model: &Model, row: &RowRef<'_>) -> Result<String, Failure> {
        match (model.space, row.space_id) {
            (SpaceFrom::Scope(scope), _) => Ok(scope.to_owned()),
            (_, Some(space_id)) => Ok(space_id.to_owned()),
            (SpaceFrom::Parent(parent), None) => {
                Ok(self.ring.row_context(parent, row.owner).await?.space_id)
            }
            (SpaceFrom::Row, None) => Err(decryption_failure(&format!(
                "Encrypted {} rows need their space",
                model.source.table
            ))),
        }
    }

    /// The keys that open the row, by the ids its values name. The key names a Space, and the row
    /// must still belong to it. Together with the owner in the ciphertext, a row moved to another
    /// thread, user or Space fails here.
    async fn keys_for<'a>(
        &self,
        model: &Model,
        row: &RowRef<'_>,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<Arc<DataKey>>, Failure> {
        let mut keys: Vec<Arc<DataKey>> = Vec::new();
        for id in ids {
            if !keys.iter().any(|key| key.id == id) {
                keys.push(self.key_by_id(id).await?);
            }
        }
        if keys.is_empty() {
            return Ok(keys);
        }
        let space_id = self.space_of(model, row).await?;
        if keys.iter().any(|key| key.space_id != space_id) {
            return Err(decryption_failure(
                "Encrypted content belongs to another space",
            ));
        }
        self.remember(model, row, space_id);
        Ok(keys)
    }

    async fn key_by_id(&self, id: &str) -> Result<Arc<DataKey>, Failure> {
        match self.initial.as_ref().filter(|key| key.id == id) {
            Some(key) => Ok(key.clone()),
            None => self.ring.by_id(id).await,
        }
    }

    fn remember(&self, model: &Model, row: &RowRef<'_>, space_id: String) {
        let context = RowContext {
            space_id,
            owner: row.owner.to_owned(),
        };
        self.ring.remember(model.source, row.id, context);
    }

    /// Opens a text column.
    pub async fn open_text(
        &self,
        model: &Model,
        row: &RowRef<'_>,
        column: &'static str,
        value: String,
    ) -> Result<String, Failure> {
        let at = location(model, row, column);
        let keys = self
            .keys_for(model, row, crypto::key_id(&value).into_iter())
            .await?;
        match keys.first() {
            Some(key) => key.decrypt(&at, &value),
            None => Ok(value),
        }
    }

    /// Opens a JSON column.
    pub async fn open_json(
        &self,
        model: &Model,
        row: &RowRef<'_>,
        column: &'static str,
        value: Value,
    ) -> Result<Value, Failure> {
        let at = location(model, row, column);
        let keys = self
            .keys_for(model, row, crypto::json_key_ids(&value))
            .await?;
        if keys.is_empty() {
            return Ok(value);
        }
        crypto::open_json(value, |text| {
            let id = crypto::key_id(text).unwrap_or_default();
            let key = keys.iter().find(|key| key.id == id);
            key.ok_or_else(|| decryption_failure("Encrypted content names another key"))?
                .decrypt(&at, text)
        })
    }

    /// Whether queued messages are sealed: once the content migration made their first key, which
    /// it does when senders of the release before are gone.
    async fn outbound_active(&self) -> Result<bool, Failure> {
        Ok(self.ring.encrypts() && !self.ring.all(OUTBOUND_SCOPE).await?.is_empty())
    }

    /// What to store for these columns of one row. Leave out columns that are not written and ones
    /// set to NULL. An indexed model writes its searchable columns together, because its tokens
    /// cover the ones given here.
    pub async fn seal(
        &self,
        model: &Model,
        row: &RowRef<'_>,
        write: Write,
        given: &[(&'static str, Content)],
    ) -> Result<Stored, Failure> {
        // JSON's null is stored as it is, like SQL's.
        let nothing = |value: &Content| matches!(value, Content::Json(Value::Null));
        let mut fields = Vec::with_capacity(given.len());
        for (column, value) in given {
            let field = model.field(column).ok_or_else(|| {
                Failure::new(format!("{}.{column} holds no content", model.source.table))
            })?;
            if field.plain_keys.is_some() != matches!(value, Content::Json(_)) {
                return Err(Failure::new(format!(
                    "Unsupported write to encrypted {}.{column}",
                    model.source.table
                )));
            }
            fields.push((field, value));
        }
        let queue = matches!(model.space, SpaceFrom::Scope(_));
        let sealing = if queue {
            self.outbound_active().await?
        } else {
            self.ring.encrypts()
        };
        let searchable = model.search.filter(|_| {
            fields
                .iter()
                .any(|(field, value)| !field.hidden && !nothing(value))
        });
        if !sealing {
            // Text rewritten without encryption drops its tokens, so search matches the text
            // instead of tokens of what it used to say.
            return Ok(Stored {
                values: fields.iter().map(|(_, value)| inert(value)).collect(),
                search_tokens: searchable
                    .filter(|_| write == Write::Update)
                    .map(|_| Vec::new()),
            });
        }
        // The queue's key also marks the end of the upgrade that added these text columns: until
        // then a process of the release before could not read them sealed. Its JSON column was
        // sealed before that upgrade.
        let texts_wait = model.source.table == models::EXTERNAL_MESSAGES.table
            && fields.iter().any(|(field, _)| field.plain_keys.is_none())
            && self.ring.all(OUTBOUND_SCOPE).await?.is_empty();
        let stays =
            |value: &Content| nothing(value) || (texts_wait && matches!(value, Content::Text(_)));
        if fields.iter().all(|(_, value)| stays(value)) {
            return Ok(Stored {
                values: fields.iter().map(|(_, value)| inert(value)).collect(),
                search_tokens: None,
            });
        }
        let space_id = self.space_of(model, row).await?;
        let key = match self.initial.as_ref().filter(|key| key.space_id == space_id) {
            Some(key) => key.clone(),
            None => self.ring.current(&space_id).await?,
        };
        let mut values = Vec::with_capacity(fields.len());
        for (field, value) in &fields {
            let at = location(model, row, field.column);
            values.push(match value {
                plain if stays(plain) => inert(plain),
                Content::Text(text) => Content::Text(key.encrypt(&at, text)?),
                Content::Json(json) => {
                    let plain_keys = field.plain_keys.unwrap_or_default();
                    Content::Json(crypto::seal_json(json, plain_keys, |text| {
                        key.encrypt(&at, text)
                    })?)
                }
            });
        }
        let search_tokens = searchable.map(|search| {
            let (mut words, mut strings) = (Vec::new(), Vec::new());
            for (_, value) in fields.iter().filter(|(field, _)| !field.hidden) {
                match value {
                    Content::Text(text) => {
                        words.push(text.clone());
                        strings.push(text.as_str());
                    }
                    Content::Json(json) => {
                        words.push(history_text::search_text(json));
                        strings_in(json, &mut strings);
                    }
                }
            }
            let pairs = search == Search::PrefixesAndPairs;
            search::index(&key, &words.join("\n"), &strings.join("\n"), pairs)
        });
        self.remember(model, row, space_id);
        Ok(Stored {
            values,
            search_tokens,
        })
    }

    /// One token list per key version of the Space; a match must contain every token of one list.
    /// Empty when the Space has no keys, so it has no encrypted rows.
    pub async fn search_tokens(
        &self,
        space_id: &str,
        query: &str,
        domain: Domain,
    ) -> Result<Vec<Vec<i32>>, Failure> {
        let keys = self.ring.all_fresh(space_id).await?;
        Ok(keys
            .iter()
            .map(|key| search::query(key, query, domain))
            .collect())
    }
}

fn location<'a>(model: &Model, row: &RowRef<'a>, column: &'static str) -> Location<'a> {
    Location {
        table: model.source.table,
        column,
        row_id: row.id,
        owner: row.owner,
    }
}
