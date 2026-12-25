//! What is shown of a stored connection without opening it. Mirrors
//! `packages/adapters/src/models/model-display.ts`.

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json, trim};
use rakazo_core::sealed::digest;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::secret::{KEY, SERVER, Stored, field, kind, open, parse};
use super::server::preset;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

const DISPLAY: StoredShape<'static> = StoredShape {
    table: "secrets",
    name: "modelDisplay",
    shape: "model/display",
};

/// Whether the database itself keeps the secret, so that its text changes with it.
fn is_sealed(stored: &str) -> bool {
    stored.starts_with("v2:")
}

/// What may be kept beside a sealed connection. An address of the member's own can hold private
/// routing, so it stays sealed.
pub(super) fn shown(
    contract: &Contract,
    stored: &Stored,
    sealed: &str,
) -> Result<Option<Object>, Failure> {
    if !is_sealed(sealed) {
        return Ok(None);
    }
    let holds = |name: &str| {
        let key = field(stored, name).as_str();
        key.is_some_and(|key| !trim(key).is_empty())
    };
    let mut shown = stored.clone();
    match kind(stored) {
        KEY => shown.insert("hasKey", holds("key")),
        SERVER => {
            let url = field(stored, "baseUrl").as_str().unwrap_or_default();
            if preset(url).is_none_or(|preset| preset.base_url != url) {
                return Ok(None);
            }
            shown.insert("hasKey", holds("apiKey"));
            if let Some(headers) = field(stored, "headers").as_object() {
                shown.insert("headerNames", headers.keys().collect::<Vec<_>>());
            }
        }
        _ => return Ok(None),
    }
    shown.insert("version", digest(sealed));
    // The shape leaves out the key and everything else it does not name.
    match contract.shape("model/display", &shown.into()) {
        Ok(Value::Object(shown)) => Ok(Some(shown)),
        _ => Err(Failure::named("ZodError", "Invalid model display settings")),
    }
}

pub const SECRET: &str = r#""id", "ciphertext", "modelDisplay"::text, "createdAt""#;

/// A stored connection as its row holds it.
pub struct Secret {
    pub id: String,
    pub created: Timestamp,
    pub sealed: String,
    /// What is shown of it, as it was last kept.
    display: Option<String>,
}

/// One of the member's secrets that no Space holds.
pub async fn secret(call: &Call, id: &str) -> Result<Option<Secret>, Error> {
    let sql = format!(
        r#"SELECT {SECRET} FROM "secrets" WHERE "id" = $1 AND "userId" = $2 AND "spaceId" IS NULL"#
    );
    let params: [&dyn Param; 2] = [&id, &call.actor.user_id];
    let row = call.db.first(&sql, &params).await?;
    row.as_ref().map(Secret::read).transpose()
}

impl Secret {
    pub fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            sealed: row.try_get(1)?,
            display: row.try_get(2)?,
            created: row.try_get(3)?,
        })
    }

    fn kept(&self, call: &Call) -> Option<Object> {
        let value: Value = parse_json(self.display.as_deref()?).ok()?;
        if !value.is_truthy() || !is_sealed(&self.sealed) {
            return None;
        }
        let services = &call.services;
        let Some(read) = DISPLAY.read(services, &value) else {
            DISPLAY.warn(services, &self.id, MISMATCH, None);
            return None;
        };
        let current = read.at("version").as_str() == Some(digest(&self.sealed).as_str());
        match read {
            Value::Object(shown) if current => Some(shown),
            _ => None,
        }
    }

    /// What is in it, or nothing when it cannot be read.
    pub async fn stored(&self, call: &Call, purpose: &'static str) -> Option<Stored> {
        let services = &call.services;
        let plain = open(services, &self.sealed, &self.id, purpose).await.ok()?;
        parse(&services.contract, &plain).ok()
    }

    /// What is shown of the connection. One that is opened for it keeps the answer for the next
    /// time, and one that cannot be read shows nothing. Never decides what a run may use.
    pub async fn details(
        &self,
        call: &Call,
        purpose: &'static str,
    ) -> Result<Option<Stored>, Error> {
        if let Some(kept) = self.kept(call) {
            return Ok(Some(kept));
        }
        let Some(stored) = self.stored(call, purpose).await else {
            return Ok(None);
        };
        let services = &call.services;
        let Some(shown) = shown(&services.contract, &stored, &self.sealed)? else {
            return Ok(Some(stored));
        };
        let saving = async { self.keep(call, &shown).await.map_err(Error::into_failure) };
        services
            .log
            .best_effort("Save model display settings", saving)
            .await;
        Ok(Some(shown))
    }

    /// Whoever changed the connection meanwhile wins.
    async fn keep(&self, call: &Call, shown: &Object) -> Result<(), Error> {
        let sql = r#"UPDATE "secrets" SET "modelDisplay" = $4::text::jsonb
            WHERE "id" = $1 AND "userId" = $2 AND "spaceId" IS NULL AND "ciphertext" = $3
                AND coalesce("modelDisplay", 'null') = coalesce($5::text::jsonb, 'null')"#;
        let text = json_text(&Value::Object(shown.clone()));
        let params: [&dyn Param; 5] = [
            &self.id,
            &call.actor.user_id,
            &self.sealed,
            &text,
            &self.display,
        ];
        call.db.execute(sql, &params).await?;
        Ok(())
    }
}
