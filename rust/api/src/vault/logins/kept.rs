//! What is kept of a member's providers, each encrypted in a row of `secrets` that belongs to no
//! Space: the connections, what each provider last listed, and what each vault was last brought in
//! step with. Mirrors `credential-provider-store.ts`.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::{js, random, sealed};
use rakazo_db::lease::{Lease, assert_held};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::rpc::Call;
use crate::rpc::error::Error;

const CONNECTION: &str = "credential-provider:";
const CATALOG: &str = "credential-provider-catalog:";
const MIRROR: &str = "credential-provider-mirror:";
/// Providers one member may have connected.
const MOST: i64 = 2;
/// Logins one provider may list.
const MOST_LISTED: usize = 500;

/// A provider that a member connected.
#[derive(Clone)]
pub struct Connection {
    pub id: String,
    pub label: String,
    pub origin: String,
    /// The key both sides share, once a pairing was made.
    key: Option<String>,
    pub created: String,
    revoked: Option<String>,
}

/// What a provider offers.
#[derive(Clone)]
pub struct Catalog {
    /// Names the key it was read under.
    key: String,
    /// When the provider last answered.
    pub synced: Option<String>,
    /// When it was last asked.
    pub tried: String,
    pub items: Vec<Value>,
    /// It also takes new logins.
    saves: bool,
}

/// When a row may be written.
#[derive(Clone, Copy)]
enum When<'a> {
    /// While the member has room for another one.
    Room,
    /// While there is one to replace.
    Known,
    Held(&'a Lease),
}

fn text(value: &Value, name: &str) -> Option<String> {
    value.at(name).as_str().map(str::to_owned)
}

/// A text that may be missing, but nothing else.
fn optional(value: &Value, name: &str) -> Option<Option<String>> {
    match value.at(name) {
        Value::Undefined => Some(None),
        value => Some(Some(value.as_str()?.to_owned())),
    }
}

/// Whether a flag is missing or on.
fn flag(value: &Value, name: &str) -> Option<bool> {
    match value.at(name) {
        Value::Undefined => Some(false),
        Value::Bool(true) => Some(true),
        _ => None,
    }
}

impl Connection {
    /// A new one, which is not paired yet.
    pub fn new(label: &str, origin: String) -> Result<Self, Error> {
        Ok(Self {
            id: format!("c{}", URL_SAFE_NO_PAD.encode(random::bytes::<12>()?)),
            label: label.to_owned(),
            origin,
            key: None,
            created: Timestamp::now().iso(),
            revoked: None,
        })
    }

    fn read(id: &str, value: &Value) -> Option<Self> {
        (value.at("v").as_number() == Some(1.0)).then_some(())?;
        Some(Self {
            id: id.to_owned(),
            label: text(value, "label")?,
            origin: text(value, "origin")?,
            key: optional(value, "key")?,
            created: text(value, "createdAt")?,
            revoked: optional(value, "revokedAt")?,
        })
    }

    fn written(&self) -> String {
        let mut written = json!({ "v": 1, "label": self.label, "origin": self.origin });
        let after = [
            ("key", self.key.as_ref()),
            ("createdAt", Some(&self.created)),
            ("revokedAt", self.revoked.as_ref()),
        ];
        if let Some(fields) = written.as_object_mut() {
            let given = after
                .into_iter()
                .filter_map(|(name, text)| Some((name, text?)));
            fields.extend(given.map(|(name, text)| (name.to_owned(), text.as_str().into())));
        }
        written.to_string()
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.as_ref().is_some_and(|at| !at.is_empty())
    }

    /// The key, where it was paired and not revoked.
    pub fn key(&self) -> Option<sealed::Key> {
        let key = self.key.as_ref().filter(|_| !self.is_revoked())?;
        let key: [u8; 32] = URL_SAFE_NO_PAD.decode(key).ok()?.try_into().ok()?;
        Some(key.into())
    }

    fn key_name(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.key.as_deref().unwrap_or_default()))
    }

    /// Adds it, unless the member has as many as they may.
    pub async fn add(&self, call: &Call) -> Result<(), Error> {
        let kind = format!("{CONNECTION}{}", self.id);
        write(call, &kind, &self.written(), When::Room).await
    }

    /// Gives it another key and says what the member pastes at the provider, which is shown once.
    pub async fn pair(mut self, call: &Call) -> Result<String, Error> {
        let key = URL_SAFE_NO_PAD.encode(random::bytes::<32>()?);
        let pairing = format!("ecp1.{}.{}.{key}", self.id, call.actor.user_id);
        self.key = Some(key);
        let kind = format!("{CONNECTION}{}", self.id);
        write(call, &kind, &self.written(), When::Known).await?;
        Ok(pairing)
    }

    /// What the provider last listed under the key it has now. Once paired again it has no new key
    /// yet, so a list from before does not count.
    pub async fn catalog(&self, call: &Call) -> Result<Option<Catalog>, Error> {
        let contract = &call.services.contract;
        let read = |value: &Value| Catalog::read(contract, value);
        let saved = parsed(call, &format!("{CATALOG}{}", self.id), read).await?;
        Ok(saved.filter(|saved| saved.key == self.key_name()))
    }

    /// Keeps what the provider just listed.
    pub async fn listed(
        &self,
        call: &Call,
        (items, saves): (Vec<Value>, bool),
        lease: &Lease,
    ) -> Result<Catalog, Error> {
        let now = Timestamp::now().iso();
        let catalog = Catalog {
            key: self.key_name(),
            synced: Some(now.clone()),
            tried: now,
            items,
            saves,
        };
        catalog.keep(call, &self.id, lease).await?;
        Ok(catalog)
    }

    /// Notes that the provider was asked and did not answer. What it last listed stays.
    pub async fn missed(&self, call: &Call, lease: &Lease) -> Result<(), Error> {
        let saved = self.catalog(call).await?;
        let nothing = || Catalog {
            key: self.key_name(),
            synced: None,
            tried: String::new(),
            items: Vec::new(),
            saves: false,
        };
        let catalog = Catalog {
            tried: Timestamp::now().iso(),
            ..saved.unwrap_or_else(nothing)
        };
        catalog.keep(call, &self.id, lease).await
    }

    /// Forgets it and what it listed.
    pub async fn remove(&self, call: &Call) -> Result<(), Error> {
        let kinds = [CONNECTION, CATALOG].map(|kind| format!("{kind}{}", self.id));
        let sql = r#"DELETE FROM "secrets" WHERE "userId" = $1 AND "spaceId" IS NULL AND "kind" = ANY($2)"#;
        let params: [&dyn Param; 2] = [&call.actor.user_id, &kinds.as_slice()];
        call.db.execute(sql, &params).await?;
        Ok(())
    }
}

/// The usable logins of a list, and whether the provider takes new ones. One that breaks the rules
/// is left out.
pub fn usable(contract: &Contract, value: &Value) -> Option<(Vec<Value>, bool)> {
    let items = value.at("items").as_array()?;
    if items.len() > MOST_LISTED {
        return None;
    }
    let usable = items.iter();
    let usable = usable.filter_map(|item| contract.shape("logins/item", item).ok());
    Some((usable.collect(), flag(value, "saves")?))
}

impl Catalog {
    fn read(contract: &Contract, value: &Value) -> Option<Self> {
        let items = value.at("items").as_array()?.iter();
        let items = items.map(|item| contract.shape("logins/item", item).ok());
        Some(Self {
            key: text(value, "keyId")?,
            synced: match value.at("syncedAt") {
                Value::Null => None,
                at => Some(at.as_str()?.to_owned()),
            },
            tried: text(value, "triedAt")?,
            items: items.collect::<Option<_>>()?,
            saves: flag(value, "saves")?,
        })
    }

    async fn keep(&self, call: &Call, connection: &str, lease: &Lease) -> Result<(), Error> {
        let mut written = json!({
            "keyId": self.key,
            "syncedAt": self.synced,
            "triedAt": self.tried,
            "items": self.items,
        });
        if let Some(fields) = written.as_object_mut().filter(|_| self.saves) {
            fields.insert("saves".into(), true.into());
        }
        let kind = format!("{CATALOG}{connection}");
        write(call, &kind, &js::json_text(&written), When::Held(lease)).await
    }

    pub fn item(&self, id: &str) -> Option<&Value> {
        self.items
            .iter()
            .find(|item| item.at("id").as_str() == Some(id))
    }
}

/// What a row holds, or nothing where there is none or it cannot be understood.
async fn parsed<T>(
    call: &Call,
    kind: &str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Option<T>, Error> {
    let sql = r#"SELECT "id", "ciphertext" FROM "secrets" WHERE "userId" = $1 AND "spaceId" IS NULL AND "kind" = $2
        ORDER BY "createdAt" DESC LIMIT 1"#;
    let row = call.db.first(sql, &[&call.actor.user_id, &kind]).await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let sealer = &call.services.sealer;
    let opened = sealer.open(row.try_get(1)?, row.try_get(0)?).await?;
    let value = js::parse_json::<Value>(&opened).ok();
    let read = value.as_ref().and_then(read);
    if read.is_none() {
        let kind = kind.split(':').next();
        let message = "credential provider state could not be read";
        call.services.log.warn(message, &[("kind", kind.into())]);
    }
    Ok(read)
}

/// Puts a row in the place of any other of its kind.
async fn write(call: &Call, kind: &str, value: &str, when: When<'_>) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let id = hex::encode(random::bytes::<12>()?);
    let stored = call.services.sealer.seal(value, &id).await?;
    let tx = call.db.begin(Options::default()).await?;
    if let When::Held(lease) = when {
        assert_held(&tx, lease.key(), lease.fence(), Duration::ZERO).await?;
    }
    let lock = async |tx: &Transaction, name: &str| {
        let sql = "SELECT pg_advisory_xact_lock(hashtext($1))::text";
        tx.rows(sql, &[&format!("{name}{user}")]).await
    };
    if matches!(when, When::Room) {
        lock(&tx, CONNECTION).await?;
        let sql = r#"SELECT count(DISTINCT "kind") FROM "secrets"
            WHERE "userId" = $1 AND "spaceId" IS NULL AND starts_with("kind", $2)"#;
        let row = tx.first(sql, &[user, &CONNECTION]).await?;
        let count: Option<i64> = row.map(|row| row.try_get(0)).transpose()?;
        if count >= Some(MOST) {
            let message = format!("Disconnect a provider first; up to {MOST} can be connected.");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
    }
    // Two at once would each add a row beside the one they replace.
    lock(&tx, kind).await?;
    let sql = r#"DELETE FROM "secrets" WHERE "userId" = $1 AND "spaceId" IS NULL AND "kind" = $2"#;
    let replaced = tx.execute(sql, &[user, &kind]).await?;
    if matches!(when, When::Known) && replaced == 0 {
        return Err(not_found());
    }
    let sql = r#"INSERT INTO "secrets" ("id", "userId", "kind", "ciphertext", "createdAt") VALUES ($1, $2, $3, $4, $5)"#;
    let params: [&dyn Param; 5] = [&id, user, &kind, &stored, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(tx.commit().await?)
}

pub fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Provider not found").into()
}

pub async fn connection(call: &Call, id: &str) -> Result<Option<Connection>, Error> {
    let kind = format!("{CONNECTION}{id}");
    parsed(call, &kind, |value| Connection::read(id, value)).await
}

/// The member's connections, oldest first.
pub async fn connections(call: &Call) -> Result<Vec<Connection>, Error> {
    let sql = r#"SELECT "kind" FROM "secrets" WHERE "userId" = $1 AND "spaceId" IS NULL AND starts_with("kind", $2)
        GROUP BY "kind" ORDER BY min("createdAt")"#;
    let rows = call
        .db
        .rows(sql, &[&call.actor.user_id, &CONNECTION])
        .await?;
    let mut connections = Vec::new();
    for row in rows {
        let kind: &str = row.try_get(0)?;
        let id = kind.strip_prefix(CONNECTION).unwrap_or_default();
        let is_id = (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|one| one.is_ascii_alphanumeric() || matches!(one, b'_' | b'-'));
        if is_id {
            connections.extend(connection(call, id).await?);
        }
    }
    Ok(connections)
}

/// What a vault was last brought in step with. The account's has no Space.
pub async fn mark(call: &Call, space: Option<&str>) -> Result<Option<String>, Error> {
    let kind = format!("{MIRROR}{}", space.unwrap_or_default());
    parsed(call, &kind, |value| text(value, "mark")).await
}

pub async fn set_mark(
    call: &Call,
    space: Option<&str>,
    mark: &str,
    lease: &Lease,
) -> Result<(), Error> {
    let kind = format!("{MIRROR}{}", space.unwrap_or_default());
    let mark = json!({ "mark": mark }).to_string();
    write(call, &kind, &mark, When::Held(lease)).await
}
