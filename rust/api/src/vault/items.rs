//! The items as their owner sees and changes them. Mirrors `vault-items.ts` and `botSecretMetadataDto`
//! in `apps/api/src/routes/bots.ts`.

use std::collections::HashSet;

use futures_util::{StreamExt, TryStreamExt, stream};
use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Name, Param, Timestamp};
use unicode_normalization::UnicodeNormalization;
use url::Url;

use super::bots::{Allowed, Choice, allowed, choose};
use super::destination::{self, Destination, kind, other_site};
use super::values::{self, SEALED, Sealed};
use super::{HELD, Refusal, Scope, not_found};
use crate::routes::{moment, text};
use crate::rpc::error::Error;

/// Values opened at once for a list: a key service may be behind each.
const OPENING: usize = 8;
const UNSUPPORTED: &str = "This item can't be used that way";

/// What a list shows of a value, never the protected part.
fn preview(contract: &Contract, kind: &str, value: &str) -> Option<Object> {
    if kind == "contact" {
        let contact = values::contact(contract, value)?;
        return Some([("contact", contact)].into_iter().collect());
    }
    if kind == "card" {
        let summary = card_summary(&values::card(contract, value)?);
        return Some([("card", summary)].into_iter().collect());
    }
    let login = values::login(contract, value).ok()?;
    let mut shown = Object::new();
    if let Some(name) = values::username(&login).filter(|name| !name.is_empty()) {
        shown.insert("username", name);
    }
    if login.at("otp").is_truthy() {
        shown.insert("otp", true);
    }
    Some(shown)
}

/// The card network a number belongs to.
fn brand(number: &str) -> &'static str {
    let first = |digits: usize| number.get(..digits).and_then(|start| start.parse().ok());
    let (one, two, three, four): (Option<u32>, Option<u32>, Option<u32>, Option<u32>) =
        (first(1), first(2), first(3), first(4));
    match (one, two, three, four) {
        (Some(4), ..) => "Visa",
        (_, Some(51..=55), ..) | (.., Some(2221..=2720)) => "Mastercard",
        (_, Some(34 | 37), ..) => "Amex",
        (.., Some(6011)) | (_, Some(65), ..) | (_, _, Some(644..=649 | 622), _) => "Discover",
        (_, Some(36 | 38), ..) | (_, _, Some(300..=305), _) => "Diners Club",
        (.., Some(3528..=3589)) => "JCB",
        (_, Some(62), ..) => "UnionPay",
        _ => "Card",
    }
}

fn card_summary(card: &Value) -> Value {
    let number = card.at("number").as_str().unwrap_or_default();
    let last = number.get(number.len().saturating_sub(4)..);
    let mut summary: Object = [
        ("brand", Value::from(brand(number))),
        ("last4", last.into()),
    ]
    .into_iter()
    .collect();
    for part in ["expMonth", "expYear", "name", "billing"] {
        summary.insert(part, card.at(part).clone());
    }
    summary.into()
}

/// What an item is called when its owner gave it no title.
fn untitled(name: &str, origin: &str, preview: Option<&Object>) -> String {
    let part = |kind, field| preview.and_then(|shown| shown.get(kind)?.at(field).as_str());
    if let (Some(brand), Some(last)) = (part("card", "brand"), part("card", "last4")) {
        return format!("{brand} ·· {last}");
    }
    if let Some(name) = part("contact", "name").filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let Ok(site) = Url::parse(origin) else {
        return name.to_owned();
    };
    let host = site.host_str().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    match site.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// The title a new item shows when its owner gives none.
pub fn default_title(
    contract: &Contract,
    origin: &str,
    kind: &str,
    value: &str,
) -> Result<String, Refusal> {
    let value = values::canonical(contract, kind, value)?;
    let shown = matches!(kind, "card" | "contact").then(|| preview(contract, kind, &value));
    Ok(untitled("", origin, shown.flatten().as_ref()))
}

/// The saved items in order of name, or the one with a name.
pub async fn list(scope: &Scope<'_>, name: Option<&str>) -> Result<Vec<Value>, Error> {
    let vault = scope.vault(&scope.call.db).await?;
    let sql = format!(
        r#"SELECT {SEALED}, "name", "origin", "auth", "title", "note", "policy", "alsoOn", "createdAt", "updatedAt"
        FROM "vault_credentials" WHERE {HELD} AND ($3::text IS NULL OR "name" = $3) ORDER BY "name""#
    );
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let rows = scope.call.db.rows(&sql, &params).await?;
    let ids = rows.iter().map(|row| row.try_get(0));
    let ids = ids.collect::<Result<Vec<String>, _>>()?;
    let allowed = allowed(scope, &ids).await?;
    let shown = rows.into_iter().zip(allowed);
    let shown = shown.map(|(row, allowed)| show(scope, row, allowed));
    stream::iter(shown).buffered(OPENING).try_collect().await
}

pub async fn one(scope: &Scope<'_>, name: &str) -> Result<Value, Error> {
    let item = list(scope, Some(name)).await?.pop();
    let missing = || ClientError::new(Kind::Conflict, "Credential was not saved").into();
    item.ok_or_else(missing)
}

async fn show(scope: &Scope<'_>, row: Row, allowed: Allowed) -> Result<Value, Error> {
    let services = &scope.call.services;
    let sealed = Sealed::read(&row)?;
    let name: String = row.try_get(4)?;
    let origin: String = row.try_get(5)?;
    let auth = destination::auth(services, &row.try_get::<_, serde_json::Value>(6)?.into());
    let read = auth.as_ref().map(kind);
    let mut shown = None;
    if let Some(kind @ ("login" | "card" | "contact")) = read {
        let value = sealed.open(scope.call).await.ok();
        shown = value.and_then(|value| preview(&services.contract, kind, &value));
        if shown.is_none() {
            let fields = [("itemId", sealed.id.as_str().into())];
            let message = "vault item could not be read for its preview";
            services.log.warn(message, &fields);
        }
    }
    // One that could not be saved today can only be removed.
    let auth = auth.filter(|auth| Destination::new(services, &name, &origin, auth).is_ok());
    let title: String = row.try_get(7)?;
    let title = match title.as_str() {
        "" => untitled(&name, &origin, shown.as_ref()),
        _ => title,
    };
    let policy = match row.try_get(9)? {
        policy @ ("off" | "ask") => policy,
        _ => "allow",
    };
    let mut item: Object = [
        ("name", Value::from(name)),
        ("origin", origin.into()),
        ("title", title.into()),
        ("note", text(&row, 8)?),
        ("policy", policy.into()),
        ("allBots", (!allowed.limited).into()),
        ("botIds", allowed.bots.into()),
        ("createdAt", moment(&row, 11)?),
        ("updatedAt", moment(&row, 12)?),
    ]
    .into_iter()
    .collect();
    if let Some(shown) = shown {
        item.insert("preview", shown);
    }
    if auth.as_ref().is_some_and(|auth| kind(auth) == "login") {
        item.insert("alsoOn", row.try_get::<_, Vec<String>>(10)?);
    }
    item.insert("auth", auth.unwrap_or(Value::Null));
    Ok(item.into())
}

/// A free name for a new item, from its title: "Home" becomes `home`, and a second one `home-2`. A
/// title with no letters to use gives the item's kind.
pub async fn new_name(scope: &Scope<'_>, title: &str, kind: &str) -> Result<String, Error> {
    let title = title.nfkd().collect::<String>().to_lowercase();
    let mut name = String::new();
    for one in title.chars() {
        match one {
            'a'..='z' => name.push(one),
            '0'..='9' if !name.is_empty() => name.push(one),
            _ if name.is_empty() || name.ends_with('-') => {}
            _ => name.push('-'),
        }
    }
    let name = name.strip_suffix('-').unwrap_or(&name);
    let stem = match name.get(..56).unwrap_or(name) {
        "" => kind,
        stem => stem,
    };
    let vault = scope.vault(&scope.call.db).await?;
    let sql = format!(
        r#"SELECT "name" FROM "vault_credentials" WHERE {HELD} AND starts_with("name", $3)"#
    );
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &stem];
    let rows = scope.call.db.rows(&sql, &params).await?;
    let taken = rows.iter().map(|row| row.try_get(0));
    let taken = taken.collect::<Result<HashSet<&str>, _>>()?;
    let numbered = (2_u32..).map(|number| format!("{stem}-{number}"));
    let mut names = std::iter::once(stem.to_owned()).chain(numbered);
    let free = names.find(|name| !taken.contains(name.as_str()));
    Ok(free.unwrap_or_default())
}

/// What people call an item, when bots may use it and where else a login fills.
#[derive(Default)]
pub struct Labels<'a> {
    pub title: Option<&'a str>,
    pub note: Option<&'a str>,
    pub policy: Option<&'a str>,
    pub also_on: Option<Vec<&'a str>>,
    pub bots: Choice,
}

/// The labels an item of its kind can have, as they are saved.
pub struct Checked<'a> {
    pub title: Option<Name<'a>>,
    pub note: Option<&'a str>,
    pub policy: Option<&'a str>,
    pub also_on: Option<Vec<String>>,
}

impl<'a> Labels<'a> {
    pub fn check(
        &self,
        scope: &Scope<'_>,
        kind: Option<&str>,
        origin: &str,
    ) -> Result<Checked<'a>, Refusal> {
        // A contact is no secret, so bots always see it. Only a login can ask first.
        let unsupported = self.policy.is_some() && kind == Some("contact")
            || self.policy == Some("ask") && kind != Some("login");
        let elsewhere = self.also_on.as_ref().is_some_and(|sites| !sites.is_empty());
        if unsupported || elsewhere && kind != Some("login") {
            return Err(Refusal::given(UNSUPPORTED));
        }
        let services = &scope.call.services;
        let sites = self.also_on.as_ref().map(|sites| {
            let mut kept: Vec<String> = Vec::new();
            for typed in sites {
                let site = other_site(services, typed).ok_or_else(|| {
                    Refusal::given("Invalid credential destination — every other site must be an HTTPS address a login can be saved for")
                })?;
                if site != origin && !kept.contains(&site) {
                    kept.push(site);
                }
            }
            Ok::<_, Refusal>(kept)
        });
        Ok(Checked {
            title: self.title.map(Name),
            note: self.note,
            policy: self.policy,
            also_on: sites.transpose()?,
        })
    }
}

/// Changes only what people call an item, when to use it and which bots may.
pub async fn relabel(scope: &Scope<'_>, name: &str, labels: &Labels<'_>) -> Result<(), Refusal> {
    let tx = scope.call.db.begin(Options::default()).await?;
    scope.lock(&tx).await?;
    scope.check_in_use(&tx).await?;
    let vault = scope.vault(&tx).await?;
    let sql = format!(
        r#"SELECT "id", "auth", "origin" FROM "vault_credentials" WHERE {HELD} AND "name" = $3"#
    );
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let row = tx.first(&sql, &params).await?.ok_or_else(not_found)?;
    let (id, origin): (String, String) = (row.try_get(0)?, row.try_get(2)?);
    let stored: serde_json::Value = row.try_get(1)?;
    let auth = destination::auth(&scope.call.services, &stored.into());
    let given = labels.check(scope, auth.as_ref().map(kind), &origin)?;
    save_labels(&tx, &id, &given).await?;
    choose(&tx, scope, &id, &labels.bots).await?;
    Ok(tx.commit().await?)
}

async fn save_labels(tx: &Transaction, id: &str, given: &Checked<'_>) -> Result<(), Error> {
    let Checked {
        title,
        note,
        policy,
        also_on,
    } = given;
    if title.is_none() && note.is_none() && policy.is_none() && also_on.is_none() {
        return Ok(());
    }
    let sql = r#"UPDATE "vault_credentials" SET "title" = coalesce($2, "title"), "note" = coalesce($3, "note"),
            "policy" = coalesce($4, "policy"), "alsoOn" = coalesce($5, "alsoOn"), "updatedAt" = $6
        WHERE "id" = $1"#;
    let params: [&dyn Param; 6] = [&id, title, note, policy, also_on, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// A saved value for its owner to read, who has just confirmed who they are.
pub async fn reveal(scope: &Scope<'_>, name: &str) -> Result<Value, Error> {
    let vault = scope.vault(&scope.call.db).await?;
    let sql =
        format!(r#"SELECT {SEALED}, "auth" FROM "vault_credentials" WHERE {HELD} AND "name" = $3"#);
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let row = scope.call.db.first(&sql, &params).await?;
    let row = row.ok_or_else(not_found)?;
    let services = &scope.call.services;
    let value = Sealed::read(&row)?.open(scope.call).await?;
    let auth = destination::auth(services, &row.try_get::<_, serde_json::Value>(4)?.into());
    let unreadable = || rakazo_core::failure::Failure::new("Vault item is not of its kind");
    let (part, value) = match auth.as_ref().map(kind) {
        Some("login") => {
            let login = values::login(&services.contract, &value);
            return Ok(login.map_err(|_| unreadable())?);
        }
        Some("card") => {
            let card = values::card(&services.contract, &value);
            ("card", card.ok_or_else(unreadable)?)
        }
        _ => ("value", value.into()),
    };
    Ok([(part, value)].into_iter().collect::<Object>().into())
}

pub async fn remove(scope: &Scope<'_>, name: &str) -> Result<bool, Error> {
    let tx = scope.call.db.begin(Options::default()).await?;
    scope.lock(&tx).await?;
    let vault = scope.vault(&tx).await?;
    let sql = format!(r#"DELETE FROM "vault_credentials" WHERE {HELD} AND "name" = $3"#);
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let removed = tx.execute(&sql, &params).await? > 0;
    tx.commit().await?;
    Ok(removed)
}
