//! The protected values: how they are stored, and what is in them. Mirrors `vault-values.ts` and
//! the value half of `packages/contracts/src/bots/bot-secrets.ts`.

use std::sync::Arc;

use rakazo_contract::Contract;
use rakazo_contract::issue::{Issue, Segment};
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_db::Row;
use rakazo_db::content::crypto::{DataKey, Location, PREFIX, decryption_failure, key_id};
use rakazo_db::query::Queries;

use super::{Refusal, Vault};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// A stored value, with the vault it is in, which is part of its encryption.
pub struct Sealed {
    pub id: String,
    pub vault: Vault,
    pub stored: String,
}

/// The columns `Sealed::read` takes.
pub const SEALED: &str = r#""id", "userId", "spaceId", "ciphertext""#;

pub enum Unopened {
    /// Nobody can read it any more.
    Lost(Failure),
    /// Whether it can be read is not known now.
    Unknown(Failure),
}

impl From<Unopened> for Error {
    fn from(error: Unopened) -> Self {
        let (Unopened::Lost(failure) | Unopened::Unknown(failure)) = error;
        failure.into()
    }
}

impl Vault {
    /// The scope of the vault's keys. No Space's id looks like one.
    fn keys(&self) -> String {
        match &self.space_id {
            Some(space) => format!("vault:{space}"),
            None => format!("user:{}", self.user_id),
        }
    }

    fn location<'a>(&'a self, id: &'a str) -> Location<'a> {
        Location {
            table: "vault_credentials",
            column: "ciphertext",
            row_id: id,
            owner: &self.user_id,
        }
    }
}

impl Sealed {
    pub fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            vault: Vault {
                user_id: row.try_get(1)?,
                space_id: row.try_get(2)?,
            },
            stored: row.try_get(3)?,
        })
    }

    pub async fn open(&self, call: &Call) -> Result<String, Unopened> {
        if self.stored.starts_with(PREFIX) {
            let key = self.key(call).await?;
            let at = self.vault.location(&self.id);
            return key.decrypt(&at, &self.stored).map_err(Unopened::Lost);
        }
        let opened = call.services.sealer.open(&self.stored, &self.id).await;
        opened.map_err(|failure| match failure.name() {
            "AbortError" => Unopened::Unknown(failure),
            _ => Unopened::Lost(failure),
        })
    }

    /// The key the value names, which must be one of its own vault's.
    async fn key(&self, call: &Call) -> Result<Arc<DataKey>, Unopened> {
        let lost = |message| Unopened::Lost(decryption_failure(message));
        let id = key_id(&self.stored).ok_or_else(|| lost("Vault item names no key"))?;
        let ring = call.services.db.vault().ring();
        let key = match ring.by_id(id).await {
            Ok(key) => key,
            Err(failure) => {
                // A key that is there but does not open now may open later.
                let sql = r#"SELECT 1 FROM "space_keys" WHERE "id" = $1"#;
                return match call.db.first(sql, &[&id]).await {
                    Ok(None) => Err(lost("Vault item names a key that no longer exists")),
                    Ok(Some(_)) => Err(Unopened::Unknown(failure)),
                    Err(error) => Err(Unopened::Unknown(error.into())),
                };
            }
        };
        if key.space_id == self.vault.keys() {
            Ok(key)
        } else {
            Err(lost("Vault item names another vault's key"))
        }
    }
}

/// Seals a value under its vault's key once `content-encryption migrate` has made one. Until then
/// it is stored as the previous release reads it.
pub async fn seal(call: &Call, vault: &Vault, id: &str, value: &str) -> Result<String, Error> {
    let ring = call.services.db.vault().ring();
    if ring.encrypts() {
        let sql =
            r#"SELECT "id" FROM "space_keys" WHERE "spaceId" = $1 ORDER BY "version" DESC LIMIT 1"#;
        if let Some(row) = call.db.first(sql, &[&vault.keys()]).await? {
            let key = ring.by_id(row.try_get(0)?).await?;
            return Ok(key.encrypt(&vault.location(id), value)?);
        }
    }
    Ok(call.services.sealer.seal(value, id).await?)
}

/// A login's field.
fn field(label: &str, value: &Value, hidden: bool) -> Value {
    let field = [
        ("label", Value::from(label)),
        ("value", value.clone()),
        ("hidden", hidden.into()),
    ];
    field.into_iter().collect::<Object>().into()
}

/// The login an export names: its username, when it has one, and its password.
pub fn plain_login(username: &Value, password: &Value) -> Value {
    let named = username
        .as_str()
        .is_some_and(|name| !js::trim(name).is_empty());
    let username = named.then(|| field("Username", username, false));
    let fields = username
        .into_iter()
        .chain([field("Password", password, true)]);
    login_of(fields.collect())
}

fn login_of(fields: Vec<Value>) -> Value {
    [("fields", fields)].into_iter().collect::<Object>().into()
}

/// Whether a login's values live with an external provider, so that only a reference is stored.
pub fn is_external(value: &str) -> bool {
    js::parse_json(value).is_ok_and(|value| names_provider(&value))
}

fn names_provider(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|value| value.contains("external"))
}

/// Reads a login's value, also one saved before logins had fields.
pub fn login(contract: &Contract, text: &str) -> Result<Value, Vec<Issue>> {
    let value: Value = js::parse_json(text).map_err(|_| Vec::new())?;
    if names_provider(&value) {
        return Ok(login_of(Vec::new()));
    }
    let (username, password) = (value.at("username"), value.at("password"));
    let fits = |value: &Value, most| {
        let length = value.as_str().map(js::length);
        length.is_some_and(|length| (1..=most).contains(&length))
    };
    if fits(username, 512) && fits(password, 4096) {
        let fields = [
            field("Username", username, false),
            field("Password", password, true),
        ];
        return Ok(login_of(fields.into()));
    }
    contract.shape("vault/login", &value)
}

/// A login as it is stored.
pub fn login_text(contract: &Contract, login: &Value) -> Result<String, Refusal> {
    let login = contract.shape("vault/login", login);
    Ok(js::json_text(
        &login.map_err(|issues| unusable_login(&issues))?,
    ))
}

fn unusable_login(issues: &[Issue]) -> Refusal {
    let key =
        |issue: &Issue| matches!(issue.path().next(), Some(Segment::Key(key)) if key == "otp");
    Refusal::given(if issues.iter().any(key) {
        "This authenticator key can't be read."
    } else {
        "A website login needs a label and a value for every field"
    })
}

pub fn card(contract: &Contract, text: &str) -> Option<Value> {
    let value = js::parse_json(text).ok()?;
    contract.shape("vault/card", &value).ok()
}

pub fn contact(contract: &Contract, text: &str) -> Option<Value> {
    let value = js::parse_json(text).ok()?;
    contract.shape("vault/contact", &value).ok()
}

/// What a login shows of itself: its first field that is not hidden.
pub fn username(login: &Value) -> Option<&str> {
    let mut fields = login.at("fields").as_array().unwrap_or_default().iter();
    fields
        .find(|field| !field.at("hidden").is_truthy())?
        .at("value")
        .as_str()
}

/// A value as it is saved: a login, card or contact in its current form, so that every reader finds
/// the one, and anything else as it is.
pub fn canonical(contract: &Contract, kind: &str, text: &str) -> Result<String, Refusal> {
    let saved = match kind {
        "login" => {
            let login = login(contract, text).map_err(|issues| unusable_login(&issues))?;
            let mut kept = login;
            if let Value::Object(login) = &mut kept
                && !login.get("otp").is_some_and(Value::is_truthy)
            {
                login.insert("otp", Value::Undefined);
            }
            return login_text(contract, &kept);
        }
        "card" => card(contract, text).ok_or("Invalid card"),
        "contact" => contact(contract, text).ok_or("Invalid contact"),
        _ => return Ok(text.to_owned()),
    };
    saved
        .map(|value| js::json_text(&value))
        .map_err(Refusal::given)
}
