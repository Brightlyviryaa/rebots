//! Logins whose values stay with a password manager that a member runs themselves. A provider in
//! front of it says which logins there are, and the vault keeps only what points at them. Mirrors
//! `packages/adapters/src/credential-providers`.

mod gateway;
pub mod kept;
mod mirror;
mod read;

use std::time::Duration;

use futures_util::{StreamExt, TryStreamExt, stream};
use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js;
use rakazo_core::logging::Logger;
use rakazo_db::Row;
use rakazo_db::lease::{Lease, LeaseError};
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use url::Url;

pub use mirror::{forget, mirror, record, refresh};
pub use read::{Failed, Reads, read};

use super::destination::{self, Destination, kind};
use super::items::Labels;
use super::save::{Place, Provided, Save};
use super::values::{SEALED, Sealed, Unopened};
use super::{HELD, Refusal, Scope};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Saved logins opened at once.
const OPENING: usize = 8;
const LEASED: Duration = Duration::from_secs(30);
/// How often a piece of work that another process does is tried, and how long between.
const TURNS: usize = 10;
const TURN: Duration = Duration::from_millis(300);

/// The providers this server lets its members connect.
pub struct Logins {
    /// The addresses as the server's settings name them.
    named: String,
    reads: Reads,
}

/// An address of a provider as addresses are compared, where it is one of a site and nothing more.
/// A provider listens on a private address, so it needs no encryption.
pub fn site(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    let is_bare = url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty)
        && url.path() == "/";
    let is_web = matches!(url.scheme(), "http" | "https");
    (is_bare && is_web).then(|| url.origin().ascii_serialization())
}

impl Logins {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Self {
        Self {
            named: env("RAKAZO_CREDENTIAL_PROVIDER_ORIGINS").unwrap_or_default(),
            reads: Reads::default(),
        }
    }

    /// The providers a member may connect: each that names nobody, or them.
    pub fn origins(&self, user_id: &str, log: &Logger) -> Vec<String> {
        let mut origins = Vec::new();
        let entries = self.named.split(|one| js::is_space(one) || one == ',');
        for entry in entries.filter(|entry| !entry.is_empty()) {
            let start = entry.find("://").map_or(1, |at| at + 2);
            let bound = entry
                .rsplit_once('@')
                .filter(|(site, _)| site.len() > start);
            let Some(origin) = site(bound.map_or(entry, |(site, _)| site)) else {
                log.warn("credential provider origin ignored", &[]);
                continue;
            };
            let is_theirs =
                bound.is_none_or(|(_, people)| people.split('+').any(|id| id == user_id));
            if is_theirs && !origins.contains(&origin) {
                origins.push(origin);
            }
        }
        origins
    }
}

pub fn origins(call: &Call) -> Vec<String> {
    let services = &call.services;
    services.logins.origins(&call.actor.user_id, &services.log)
}

/// Waits for this process's turn at what one of them may do at a time.
async fn turn(call: &Call, key: &str) -> Result<Lease, LeaseError> {
    let mut left = TURNS;
    loop {
        left -= 1;
        match Lease::take(&call.db, &call.services.log, key, LEASED, None).await {
            Err(LeaseError::Held(_)) if left > 0 => tokio::time::sleep(TURN).await,
            taken => return taken,
        }
    }
}

/// What a vault holds in the place of a login's values.
#[derive(Clone, PartialEq)]
pub struct Pointer {
    pub connection: String,
    pub item: String,
    /// What the login's fields are called, and which are hidden.
    pub fields: Value,
    /// The provider makes its codes.
    pub has_code: bool,
    /// It was made from the provider's list, and goes when its item does. Nobody saved it.
    pub is_listed: bool,
}

impl Pointer {
    /// What points at an item of a provider.
    pub fn at(connection: &str, item: &Value) -> Self {
        Self {
            connection: connection.to_owned(),
            item: item.at("id").as_str().unwrap_or_default().to_owned(),
            fields: item.at("fields").clone(),
            has_code: item.at("code").is_truthy(),
            is_listed: false,
        }
    }

    fn read(contract: &Contract, text: &str) -> Option<Self> {
        let value: Value = js::parse_json(text).ok()?;
        let pointer = contract
            .shape("logins/pointer", value.at("external"))
            .ok()?;
        let text = |name| pointer.at(name).as_str().unwrap_or_default().to_owned();
        Some(Self {
            connection: text("connection"),
            item: text("item"),
            fields: pointer.at("fields").clone(),
            has_code: pointer.at("code").is_truthy(),
            is_listed: pointer.at("auto").is_truthy(),
        })
    }

    /// The value a vault stores.
    pub fn text(&self) -> String {
        let mut pointer = Object::from_iter([
            ("v", Value::from(1)),
            ("connection", self.connection.as_str().into()),
            ("item", self.item.as_str().into()),
            ("fields", self.fields.clone()),
        ]);
        for (name, is_on) in [("code", self.has_code), ("auto", self.is_listed)] {
            if is_on {
                pointer.insert(name, true);
            }
        }
        js::json_text(&Value::from(Object::from_iter([("external", pointer)])))
    }
}

/// A saved login that a provider fills.
pub struct Login {
    pub id: String,
    /// Its value as it is stored.
    pub stored: String,
    pub name: String,
    pub origin: String,
    pub title: String,
    pub note: String,
    pub updated: Timestamp,
    pub pointer: Pointer,
}

/// The columns `Saved::read` takes.
const COLUMNS: &str = r#""name", "origin", "auth", "title", "note", "updatedAt""#;

/// A saved login, which a provider may fill or not.
struct Saved {
    sealed: Sealed,
    name: String,
    origin: String,
    auth: Value,
    title: String,
    note: String,
    updated: Timestamp,
}

impl Saved {
    /// Nothing for what is no login.
    fn read(call: &Call, row: &Row) -> Result<Option<Self>, Error> {
        let auth = row.try_get::<_, serde_json::Value>(6)?.into();
        let Some(auth) = destination::auth(&call.services, &auth) else {
            return Ok(None);
        };
        if kind(&auth) != "login" {
            return Ok(None);
        }
        Ok(Some(Self {
            sealed: Sealed::read(row)?,
            name: row.try_get(4)?,
            origin: row.try_get(5)?,
            auth,
            title: row.try_get(7)?,
            note: row.try_get(8)?,
            updated: row.try_get(9)?,
        }))
    }

    /// Whether it could be saved like this today. Any other fills nowhere.
    fn is_usable(&self, call: &Call) -> bool {
        Destination::new(&call.services, &self.name, &self.origin, &self.auth).is_ok()
    }

    /// Opens it, where its values are a provider's.
    async fn open(self, call: &Call) -> Result<Option<Login>, Unopened> {
        let value = self.sealed.open(call).await?;
        let pointer = Pointer::read(&call.services.contract, &value);
        Ok(pointer.map(|pointer| Login {
            id: self.sealed.id,
            stored: self.sealed.stored,
            name: self.name,
            origin: self.origin,
            title: self.title,
            note: self.note,
            updated: self.updated,
            pointer,
        }))
    }
}

/// What to do about a saved login that cannot be opened.
#[derive(Clone, Copy, PartialEq)]
enum Unreadable {
    Fail,
    /// Leave out one that nobody can open any more.
    Skip,
    /// Leave out any, and say so in the log.
    Report,
}

/// The logins of these rows that a provider fills, in their order.
async fn opened(
    call: &Call,
    saved: Vec<Saved>,
    unreadable: Unreadable,
) -> Result<Vec<Login>, Error> {
    let mut opening = Vec::new();
    for saved in saved {
        opening.push(async move {
            let id = saved.sealed.id.clone();
            match saved.open(call).await {
                Ok(login) => Ok(login),
                Err(Unopened::Lost(_)) if unreadable == Unreadable::Skip => Ok(None),
                Err(Unopened::Lost(failure) | Unopened::Unknown(failure))
                    if unreadable == Unreadable::Report =>
                {
                    let message = "vault item could not be read for the provider mirror";
                    let level = rakazo_core::logging::Level::Warn;
                    let fields = [("itemId", id.into())];
                    call.services
                        .log
                        .emit(level, message, Some(&failure), &fields);
                    Ok(None)
                }
                Err(error) => Err(Error::from(error)),
            }
        });
    }
    let opened = stream::iter(opening).buffered(OPENING);
    let opened: Vec<Option<Login>> = opened.try_collect().await?;
    Ok(opened.into_iter().flatten().collect())
}

/// The logins of a vault, or the one with a name, by name.
async fn saved(scope: &Scope<'_>, name: Option<&str>) -> Result<Vec<Saved>, Error> {
    let vault = scope.vault(&scope.call.db).await?;
    let sql = format!(
        r#"SELECT {SEALED}, {COLUMNS} FROM "vault_credentials" WHERE {HELD} AND ($3::text IS NULL OR "name" = $3)
        ORDER BY "name""#
    );
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let rows = scope.call.db.rows(&sql, &params).await?;
    let saved = rows.iter().map(|row| Saved::read(scope.call, row));
    Ok(saved
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect())
}

/// The login with this name, where a provider fills it.
pub async fn find(scope: &Scope<'_>, name: &str) -> Result<Option<Login>, Error> {
    let mut saved = saved(scope, Some(name)).await?;
    saved.retain(|saved| saved.is_usable(scope.call));
    Ok(opened(scope.call, saved, Unreadable::Fail).await?.pop())
}

/// Every login of a vault that a provider fills. One that nobody can open is none.
pub async fn list(scope: &Scope<'_>) -> Result<Vec<Login>, Error> {
    let mut saved = saved(scope, None).await?;
    saved.retain(|saved| saved.is_usable(scope.call));
    opened(scope.call, saved, Unreadable::Skip).await
}

/// Saves what points at a provider's login, and nothing else, as only this module may.
pub async fn store(
    scope: &Scope<'_>,
    name: &str,
    site: &str,
    pointer: &Pointer,
    labels: &Labels<'_>,
    provided: Provided<'_>,
) -> Result<(), Refusal> {
    let auth = Object::from_iter([("type", "login")]).into();
    let save = Save {
        scope,
        place: Place {
            name,
            origin: site,
            auth: &auth,
        },
        value: &pointer.text(),
        labels,
        new: provided.over.is_none(),
        import: None,
        asked: None,
        provided: Some(provided),
    };
    save.store().await?;
    Ok(())
}

/// The site of an address, as it is shown.
pub fn host(site: &str) -> String {
    let host = Url::parse(site).ok().and_then(|url| {
        let host = url.host_str()?;
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })
    });
    let host = host.unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(&host).to_owned()
}

/// The sites of an item that are encrypted, each once.
pub fn sites(item: &Value) -> Vec<String> {
    let mut sites = Vec::new();
    for url in item.at("urls").as_array().unwrap_or_default() {
        let url = url.as_str().and_then(|url| Url::parse(url).ok());
        let site = url.filter(|url| url.scheme() == "https");
        let site = site.map(|url| url.origin().ascii_serialization());
        sites.extend(site.filter(|site| !sites.contains(site)));
    }
    sites
}

/// Tells the member's open vaults to read again.
fn changed(call: &Call) {
    let user = &call.actor.user_id;
    call.services
        .signals
        .space_changed(&format!("vault:{user}"), "vault");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_can_be_for_certain_members_only() {
        let named = "http://a.example:80, https://user@b.example c.example\nhttps://d.example@ann+bob https://e.example@bob,https://D.example";
        let logins = Logins::from_env(&|name| {
            (name == "RAKAZO_CREDENTIAL_PROVIDER_ORIGINS").then(|| named.to_owned())
        });
        let log = Logger::to_sink("test", |_: &str| {});
        let origins = |member| logins.origins(member, &log);
        assert_eq!(origins("ann"), ["http://a.example", "https://d.example"]);
        assert_eq!(
            origins("bob"),
            ["http://a.example", "https://d.example", "https://e.example"]
        );
        assert_eq!(origins("b"), ["http://a.example", "https://d.example"]);
    }
}
