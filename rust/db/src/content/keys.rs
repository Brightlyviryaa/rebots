//! The keys of Spaces, unwrapped for a bounded time. Mirrors `encryption/content-keys.ts`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared, WeakShared, try_join_all};
use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use tokio::time::Instant;
use tokio_postgres::Row;
use zeroize::Zeroizing;

use super::crypto::{DataKey, KEY_BYTES, random};
use super::models::Source;
use super::provider::{KeyProvider, WrapContext};
use crate::error::Error;
use crate::query::{Queries, Scoped};
use crate::row_id;
use crate::value::Param;

/// How long an unwrapped key and a Space's current version stay in memory.
const KEYS_LAST: Duration = Duration::from_secs(10 * 60);
const MAX_KEYS: usize = 20_000;
const ROWS_LAST: Duration = Duration::from_secs(60 * 60);
const MAX_ROWS: usize = 50_000;
const COLUMNS: &str = r#"id, "spaceId", version, "masterKeyId", "wrappedKey""#;

struct Cache<V> {
    lasts: Duration,
    max: usize,
    entries: HashMap<Arc<str>, Entry<V>>,
    /// Keys by when they were written, which is also the order they expire in.
    order: BTreeMap<u64, Arc<str>>,
    written: u64,
}

struct Entry<V> {
    value: V,
    expires: Instant,
    turn: u64,
}

impl<V: Clone> Cache<V> {
    fn new(lasts: Duration, max: usize) -> Mutex<Self> {
        Mutex::new(Self {
            lasts,
            max,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            written: 0,
        })
    }

    /// The value, unless it expires within `fresh_for`.
    fn get(&mut self, key: &str, fresh_for: Duration) -> Option<V> {
        let entry = self.entries.get(key)?;
        (entry.expires > Instant::now() + fresh_for).then(|| entry.value.clone())
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.order.remove(&entry.turn);
        }
    }

    fn set(&mut self, key: &str, value: V) {
        self.remove(key);
        let now = Instant::now();
        self.written += 1;
        let key: Arc<str> = key.into();
        self.order.insert(self.written, key.clone());
        let entry = Entry {
            value,
            expires: now + self.lasts,
            turn: self.written,
        };
        self.entries.insert(key, entry);
        // Expired values go too, so a key nobody asks for again does not stay in memory.
        while let Some((turn, oldest)) = self.order.first_key_value() {
            let expired = self
                .entries
                .get(oldest)
                .is_none_or(|entry| entry.expires <= now);
            if !expired && self.entries.len() <= self.max {
                break;
            }
            let turn = *turn;
            if let Some(oldest) = self.order.remove(&turn) {
                self.entries.remove(&oldest);
            }
        }
    }

    fn remove_where(&mut self, unwanted: impl Fn(&str, &V) -> bool) {
        let order = &mut self.order;
        self.entries.retain(|key, entry| {
            let gone = unwanted(key, &entry.value);
            if gone {
                order.remove(&entry.turn);
            }
            !gone
        });
    }
}

type Work<T> = BoxFuture<'static, Result<T, Failure>>;

/// Work asked for again while it runs is waited for instead of done twice.
struct Flights<T: Clone>(Arc<Mutex<HashMap<String, WeakShared<Work<T>>>>>);

struct Landing<T: Clone> {
    flights: Arc<Mutex<HashMap<String, WeakShared<Work<T>>>>>,
    key: String,
}

impl<T: Clone> Drop for Landing<T> {
    fn drop(&mut self) {
        hold(&self.flights).remove(&self.key);
    }
}

impl<T: Clone + Send + Sync + 'static> Flights<T> {
    fn new() -> Self {
        Self(Arc::default())
    }

    fn join(
        &self,
        key: &str,
        work: impl Future<Output = Result<T, Failure>> + Send + 'static,
    ) -> Shared<Work<T>> {
        let mut flights = hold(&self.0);
        if let Some(running) = flights.get(key).and_then(WeakShared::upgrade) {
            return running;
        }
        let landing = Landing {
            flights: self.0.clone(),
            key: key.to_owned(),
        };
        let work: Work<T> = Box::pin(async move {
            // Gone once the work is done or nobody waits for it any more.
            let _landing = landing;
            work.await
        });
        let shared = work.shared();
        if let Some(weak) = shared.downgrade() {
            flights.insert(key.to_owned(), weak);
        }
        shared
    }
}

/// A `space_keys` row.
#[derive(Clone, Debug)]
pub struct KeyRecord {
    pub id: String,
    pub space_id: String,
    pub version: i32,
    pub master_key_id: String,
    pub wrapped_key: String,
}

impl TryFrom<&Row> for KeyRecord {
    type Error = Error;

    fn try_from(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            space_id: row.try_get(1)?,
            version: row.try_get(2)?,
            master_key_id: row.try_get(3)?,
            wrapped_key: row.try_get(4)?,
        })
    }
}

/// The Space a row belongs to and the parent it is bound to: its thread, document or user. Both go
/// into the ciphertext, so a row moved to another one fails to decrypt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowContext {
    pub space_id: String,
    pub owner: String,
}

struct Ring {
    provider: Arc<dyn KeyProvider>,
    /// A small pool of its own, outside any caller's transaction: keys commit at once, so a caller
    /// that rolls back never leaves rows under a key that does not exist, and looking keys up
    /// cannot starve the main pool.
    db: Scoped,
    encrypt: bool,
    keys: Mutex<Cache<Arc<DataKey>>>,
    versions: Mutex<Cache<Vec<Arc<DataKey>>>>,
    rows: Mutex<Cache<RowContext>>,
    lists: Flights<Vec<Arc<DataKey>>>,
    singles: Flights<Arc<DataKey>>,
    contexts: Flights<RowContext>,
}

/// Per-Space data keys. The newest version encrypts and every version decrypts. Keys are created on
/// first use and kept unwrapped for a bounded time.
#[derive(Clone)]
pub struct KeyRing(Arc<Ring>);

/// A key of one person or one Space's vault, created only while its owner exists.
fn vault_owner(space_id: &str) -> Option<(&'static str, &str)> {
    let (table, owner) = space_id
        .strip_prefix("user:")
        .map(|owner| (r#""user""#, owner))
        .or_else(|| Some(("spaces", space_id.strip_prefix("vault:")?)))?;
    (!owner.is_empty()).then_some((table, owner))
}

impl Ring {
    async fn records(&self, space_id: &str) -> Result<Vec<KeyRecord>, Error> {
        let sql =
            format!(r#"SELECT {COLUMNS} FROM space_keys WHERE "spaceId" = $1 ORDER BY version"#);
        let rows = self.db.rows(&sql, &[&space_id]).await?;
        rows.iter().map(KeyRecord::try_from).collect()
    }

    /// Inserts the key unless its Space has that version. Returns the stored one either way.
    async fn insert(&self, record: &KeyRecord) -> Result<KeyRecord, Failure> {
        let mut values: Vec<&dyn Param> = vec![
            &record.id,
            &record.space_id,
            &record.version,
            &record.master_key_id,
            &record.wrapped_key,
        ];
        let owner = vault_owner(&record.space_id);
        let owner_id = owner.map(|(_, id)| id);
        // The statement locks the owner as a foreign key would, so a deletion either waits and then
        // shreds the new key, or commits first and leaves nothing to insert.
        let sql = match owner {
            Some((table, _)) => {
                values.push(&owner_id);
                format!(
                    r#"WITH owner AS (SELECT 1 FROM {table} WHERE id = $6 FOR KEY SHARE)
                    INSERT INTO space_keys ({COLUMNS}) SELECT $1, $2, $3, $4, $5
                    FROM owner ON CONFLICT ("spaceId", version) DO NOTHING RETURNING {COLUMNS}"#
                )
            }
            None => format!(
                r#"INSERT INTO space_keys ({COLUMNS}) VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT ("spaceId", version) DO NOTHING RETURNING {COLUMNS}"#
            ),
        };
        if let Some(row) = self.db.first(&sql, &values).await? {
            return Ok(KeyRecord::try_from(&row)?);
        }
        let stored = self.records(&record.space_id).await?;
        let same = stored.into_iter().find(|own| own.version == record.version);
        same.ok_or_else(|| match owner {
            Some(_) => Failure::named(
                "VaultKeyOwnerGoneError",
                "The member or Space that owns this vault key was deleted",
            ),
            None => Failure::new("Space key insert lost a race to a deleted key"),
        })
    }

    async fn unwrap(
        &self,
        record: &KeyRecord,
        fresh_for: Duration,
    ) -> Result<Arc<DataKey>, Failure> {
        if let Some(key) = hold(&self.keys).get(&record.id, fresh_for) {
            return Ok(key);
        }
        let context = WrapContext {
            space_id: &record.space_id,
            version: record.version,
        };
        let bytes = self
            .provider
            .unwrap(&record.master_key_id, &record.wrapped_key, context)
            .await?;
        let key = Arc::new(DataKey::new(
            record.id.clone(),
            record.space_id.clone(),
            record.version,
            &bytes,
        )?);
        hold(&self.keys).set(&record.id, key.clone());
        Ok(key)
    }

    async fn unwrap_all(
        &self,
        space_id: &str,
        fresh_for: Duration,
    ) -> Result<Vec<Arc<DataKey>>, Failure> {
        let records = self.records(space_id).await?;
        try_join_all(records.iter().map(|record| self.unwrap(record, fresh_for))).await
    }

    fn forget_versions(&self, space_id: &str) {
        hold(&self.versions).remove(space_id);
    }

    async fn generate(
        &self,
        space_id: &str,
        version: i32,
    ) -> Result<(KeyRecord, DataKey), Failure> {
        let key = Zeroizing::new(random::<KEY_BYTES>()?);
        let context = WrapContext { space_id, version };
        let wrapped = self.provider.wrap(key.as_ref(), context).await?;
        let id = row_id::create()?;
        let data_key = DataKey::new(id.clone(), space_id.to_owned(), version, key.as_ref())?;
        let record = KeyRecord {
            id,
            space_id: space_id.to_owned(),
            version,
            master_key_id: wrapped.master_key_id,
            wrapped_key: wrapped.wrapped,
        };
        Ok((record, data_key))
    }
}

impl KeyRing {
    pub(crate) fn new(provider: Arc<dyn KeyProvider>, db: Scoped, encrypt: bool) -> Self {
        Self(Arc::new(Ring {
            provider,
            db,
            encrypt,
            keys: Cache::new(KEYS_LAST, MAX_KEYS),
            versions: Cache::new(KEYS_LAST, MAX_KEYS),
            rows: Cache::new(ROWS_LAST, MAX_ROWS),
            lists: Flights::new(),
            singles: Flights::new(),
            contexts: Flights::new(),
        }))
    }

    /// Whether new content is sealed. Reads decrypt either way.
    pub fn encrypts(&self) -> bool {
        self.0.encrypt
    }

    pub fn provider(&self) -> &dyn KeyProvider {
        self.0.provider.as_ref()
    }

    /// Loads a Space's keys so they stay in memory at least `fresh_for` longer. The ones in memory
    /// stay usable until their replacements are in.
    pub async fn preload(&self, space_id: &str, fresh_for: Duration) -> Result<(), Failure> {
        let ring = self.0.clone();
        let known = hold(&ring.versions).get(space_id, fresh_for);
        let fresh = known.is_some_and(|versions| {
            let mut keys = hold(&ring.keys);
            versions
                .iter()
                .all(|key| keys.get(&key.id, fresh_for).is_some())
        });
        if fresh {
            return Ok(());
        }
        let space = space_id.to_owned();
        let load = async move {
            let keys = ring.unwrap_all(&space, fresh_for).await?;
            if let Some(newest) = keys.last() {
                let mut versions = hold(&ring.versions);
                // A rotation that finished meanwhile knows a newer version; keep it.
                let known = versions.get(&space, Duration::ZERO);
                let known = known.and_then(|known| known.last().map(|key| key.version));
                if known.is_none_or(|known| newest.version >= known) {
                    versions.set(&space, keys.clone());
                }
            }
            Ok(keys)
        };
        self.0
            .lists
            .join(&format!("preload:{space_id}"), load)
            .await?;
        Ok(())
    }

    /// Every key version of a Space, oldest first. Empty when it has none yet.
    pub async fn all(&self, space_id: &str) -> Result<Vec<Arc<DataKey>>, Failure> {
        if let Some(known) = hold(&self.0.versions).get(space_id, Duration::ZERO) {
            return Ok(known);
        }
        let (ring, space) = (self.0.clone(), space_id.to_owned());
        let load = async move {
            let keys = ring.unwrap_all(&space, Duration::ZERO).await?;
            if !keys.is_empty() {
                hold(&ring.versions).set(&space, keys.clone());
            }
            Ok(keys)
        };
        self.0.lists.join(&format!("space:{space_id}"), load).await
    }

    /// Every version straight from the store, for search: another process may have rotated the
    /// Space, and query tokens must cover its newest version.
    pub async fn all_fresh(&self, space_id: &str) -> Result<Vec<Arc<DataKey>>, Failure> {
        self.0.forget_versions(space_id);
        self.all(space_id).await
    }

    /// The key new content is encrypted with, created on first use.
    pub async fn current(&self, space_id: &str) -> Result<Arc<DataKey>, Failure> {
        match self.all(space_id).await?.pop() {
            Some(newest) => Ok(newest),
            None => self.create(space_id, 1).await,
        }
    }

    /// Adds a new version that becomes current. Older ones keep decrypting.
    pub async fn rotate(&self, space_id: &str) -> Result<Arc<DataKey>, Failure> {
        let latest = self.all_fresh(space_id).await?.pop();
        let version = latest.map_or(0, |key| key.version);
        self.create(space_id, version.saturating_add(1)).await
    }

    async fn create(&self, space_id: &str, version: i32) -> Result<Arc<DataKey>, Failure> {
        let (own, space) = (self.clone(), space_id.to_owned());
        let work = async move {
            let ring = &own.0;
            let (record, _) = ring.generate(&space, version).await?;
            let stored = ring.insert(&record).await?;
            ring.forget_versions(&space);
            let key = ring.unwrap(&stored, Duration::ZERO).await?;
            own.all(&space).await?;
            Ok(key)
        };
        let name = format!("create:{space_id}:{version}");
        self.0.singles.join(&name, work).await
    }

    /// A first key for a Space whose creation can still roll back. The caller inserts the record in
    /// the same transaction and, when that inserted it, gives the key to `Content::with_initial`
    /// for its seed writes. It is not remembered here until it is read back from the store.
    pub async fn initial(&self, space_id: &str) -> Result<(KeyRecord, Arc<DataKey>), Failure> {
        let (record, key) = self.0.generate(space_id, 1).await?;
        Ok((record, Arc::new(key)))
    }

    pub async fn by_id(&self, id: &str) -> Result<Arc<DataKey>, Failure> {
        if let Some(key) = hold(&self.0.keys).get(id, Duration::ZERO) {
            return Ok(key);
        }
        let (ring, own) = (self.0.clone(), id.to_owned());
        let load = async move {
            let sql = format!("SELECT {COLUMNS} FROM space_keys WHERE id = $1");
            let row = ring.db.first(&sql, &[&own]).await?.ok_or_else(|| {
                Failure::new("Encrypted content names a space key that no longer exists")
            })?;
            ring.unwrap(&KeyRecord::try_from(&row)?, Duration::ZERO)
                .await
        };
        self.0.singles.join(&format!("key:{id}"), load).await
    }

    /// Learns where a row belongs. A row written in an open transaction has to be told, because
    /// looking it up from outside does not find it yet.
    pub fn remember(&self, source: &Source, id: &str, context: RowContext) {
        hold(&self.0.rows).set(&format!("{}:{id}", source.table), context);
    }

    /// Where a row belongs, from rows this process has seen or from the database. It decides the
    /// row's key, not who may read it: the caller's own statement still runs in its scope.
    pub async fn row_context(
        &self,
        source: &'static Source,
        id: &str,
    ) -> Result<RowContext, Failure> {
        let name = format!("{}:{id}", source.table);
        if let Some(known) = hold(&self.0.rows).get(&name, Duration::ZERO) {
            return Ok(known);
        }
        let (ring, own, entry) = (self.0.clone(), id.to_owned(), name.clone());
        let load = async move {
            let row = ring.db.first(source.context, &[&own]).await?;
            let row = row.ok_or_else(|| {
                Failure::new(format!("Cannot resolve the space for {} row", source.table))
            })?;
            let read = |at: usize| row.try_get::<_, String>(at).map_err(Error::from);
            let context = RowContext {
                space_id: read(0)?,
                owner: read(1)?,
            };
            hold(&ring.rows).set(&entry, context.clone());
            Ok(context)
        };
        self.0.contexts.join(&name, load).await
    }

    /// The master keys that stored Space keys need and that cannot unwrap them, for example after
    /// one was removed too early. Fails when the master keys themselves are not configured right.
    pub async fn unreadable_master_keys(&self) -> Result<Vec<String>, Failure> {
        let ring = &self.0;
        ring.provider.active_key_id()?;
        let sql = format!(
            r#"SELECT DISTINCT ON ("masterKeyId") {COLUMNS} FROM space_keys ORDER BY "masterKeyId", id"#
        );
        // A database that is not migrated yet is not a problem with keys; reading content reports
        // it soon enough.
        let Ok(rows) = ring.db.rows(&sql, &[]).await else {
            return Ok(Vec::new());
        };
        let mut unreadable = Vec::new();
        for row in &rows {
            let record = KeyRecord::try_from(row)?;
            let context = WrapContext {
                space_id: &record.space_id,
                version: record.version,
            };
            let unwrapped = ring
                .provider
                .unwrap(&record.master_key_id, &record.wrapped_key, context)
                .await;
            if unwrapped.is_err() {
                unreadable.push(record.master_key_id);
            }
        }
        Ok(unreadable)
    }

    /// Drops a deleted Space's keys from memory.
    pub fn forget(&self, space_id: &str) {
        hold(&self.0.keys).remove_where(|_, key| key.space_id == space_id);
        self.0.forget_versions(space_id);
        hold(&self.0.rows).remove_where(|_, row| row.space_id == space_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_cache_forgets_what_is_old_or_too_much() {
        let cache = Cache::new(Duration::from_secs(10), 3);
        let mut cache = cache.into_inner().unwrap();
        for name in ["a", "b", "c", "a", "d"] {
            cache.set(name, name);
        }
        assert_eq!(cache.get("b", Duration::ZERO), None);
        assert_eq!(cache.get("a", Duration::ZERO), Some("a"));
        tokio::time::advance(Duration::from_secs(8)).await;
        assert_eq!(cache.get("a", Duration::from_secs(5)), None);
        assert_eq!(cache.get("a", Duration::ZERO), Some("a"));
        tokio::time::advance(Duration::from_secs(3)).await;
        cache.set("e", "e");
        assert_eq!((cache.entries.len(), cache.order.len()), (1, 1));
        cache.remove_where(|_, value| *value == "e");
        assert!(cache.entries.is_empty() && cache.order.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_work_runs_once_and_leaves_nothing_behind() {
        let flights = Flights::<u32>::new();
        let runs = Arc::new(Mutex::new(0));
        let work = || {
            let runs = runs.clone();
            async move {
                *hold(&runs) += 1;
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(7)
            }
        };
        let (one, two) = (flights.join("a", work()), flights.join("a", work()));
        let (one, two) = tokio::join!(one, two);
        assert_eq!((one.unwrap(), two.unwrap()), (7, 7));
        assert_eq!(*hold(&runs), 1);
        assert!(hold(&flights.0).is_empty());
        let left = tokio::time::timeout(Duration::from_millis(5), flights.join("a", work()));
        assert!(left.await.is_err());
        assert!(hold(&flights.0).is_empty());
    }
}
