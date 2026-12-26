//! Saving an item with its value. Mirrors `vault-save.ts`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use rakazo_contract::value::Value;
use rakazo_core::js;
use rakazo_core::locks::hold;
use rakazo_core::random;
use rakazo_db::Row;
use rakazo_db::content::crypto::key_id;
use rakazo_db::lease::{Lease, assert_held};
use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::bots::choose;
use super::destination::{self, Destination, kind, page_site, variable};
use super::items::{Checked, Labels, default_title, new_name, one, relabel};
use super::logins::Login;
use super::values::{self, SEALED, Sealed, Unopened};
use super::{CHANGED, HELD, Refusal, Scope, Vault};
use crate::rpc::error::Error;
use crate::spaces::overrides::Holder;

/// The most items one vault holds.
const MOST: i64 = 1000;
const OVERTAKEN: &str = "Credential changed while saving; retry";
const LONGEST: usize = 16_384;
/// How often a new item takes another name when somebody else just took its own.
const NAMINGS: usize = 3;

/// Where an item goes, as it was given.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub name: &'a str,
    pub origin: &'a str,
    pub auth: &'a Value,
}

/// The logins of one import, which are saved only when they are new.
#[derive(Default)]
pub struct Import {
    /// The username of each saved login by its row and value, so that each is read once.
    pub(super) usernames: Mutex<HashMap<(String, String), String>>,
    /// The vault this Space uses, when the import named none: it stops when that changes.
    pub expected: Option<Holder>,
}

/// The card of a bot that a person answered with an item.
#[derive(Clone, Copy)]
pub struct Asked<'a> {
    pub bot: &'a str,
    /// The saved login that the card is to replace for another site.
    pub replaces: Option<&'a str>,
}

/// A login that a provider fills, whose value only points at it.
#[derive(Clone, Copy)]
pub struct Provided<'a> {
    /// The login it is to replace, while that is still what was read.
    pub over: Option<&'a Login>,
    /// Saves only while this is still held.
    pub lease: Option<&'a Lease>,
}

pub struct Save<'a> {
    pub scope: &'a Scope<'a>,
    pub place: Place<'a>,
    pub value: &'a str,
    pub labels: &'a Labels<'a>,
    /// Refuses to replace an item with the name, also one saved at the same time.
    pub new: bool,
    pub import: Option<&'a Import>,
    pub asked: Option<Asked<'a>>,
    pub provided: Option<Provided<'a>>,
}

/// When a saved item was made and last changed.
pub struct Saved {
    pub created: Timestamp,
    pub updated: Timestamp,
}

/// An item as it was before a save.
struct Before {
    sealed: Sealed,
    name: String,
    origin: String,
    auth: Value,
}

/// An item with its value sealed, ready to be written.
pub struct Prepared {
    vault: Vault,
    destination: Destination,
    /// What was saved under the name when the value was prepared.
    before: Option<Before>,
    /// The value holds the key of the saved login, so it is only right for that login's value.
    keeps_key: bool,
    username: Option<String>,
    id: String,
    ciphertext: String,
}

impl Save<'_> {
    pub async fn store(&self) -> Result<Saved, Refusal> {
        retry_conflicts(|| async {
            let prepared = self.prepare().await?;
            let tx = self.scope.call.db.begin(Options::default()).await?;
            if let Some(lease) = self.provided.and_then(|provided| provided.lease) {
                assert_held(&tx, lease.key(), lease.fence(), Duration::ZERO).await?;
            }
            let saved = self.write(&tx, &prepared).await?;
            tx.commit().await?;
            Ok::<_, Refusal>(saved)
        })
        .await
    }

    async fn before(
        &self,
        db: &impl Queries,
        vault: &Vault,
        lock: &str,
    ) -> Result<Option<Before>, Error> {
        let sql = format!(
            r#"SELECT {SEALED}, "name", "origin", "auth" FROM "vault_credentials" WHERE {HELD} AND "name" = $3{lock}"#
        );
        let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &self.place.name];
        let row = db.first(&sql, &params).await?;
        let read = |row: Row| {
            Ok(Before {
                sealed: Sealed::read(&row)?,
                name: row.try_get(4)?,
                origin: row.try_get(5)?,
                auth: row.try_get::<_, serde_json::Value>(6)?.into(),
            })
        };
        row.map(read).transpose()
    }

    /// Refuses to replace what is saved under the name with something else, and to overfill a vault.
    async fn check(
        &self,
        db: &impl Queries,
        vault: &Vault,
        destination: &Destination,
        before: Option<&Before>,
    ) -> Result<(), Refusal> {
        if let Some(read) = self.provided.and_then(|provided| provided.over)
            && !before.is_some_and(|before| {
                before.sealed.id == read.id && before.sealed.stored == read.stored
            })
        {
            return Err(Refusal::Taken);
        }
        if let Some(before) = before {
            if self.new {
                return Err(Refusal::Taken);
            }
            let services = &self.scope.call.services;
            let saved = Destination::new(services, &before.name, &before.origin, &before.auth)?;
            let replaces = self.asked.and_then(|asked| asked.replaces);
            let moves = replaces == Some(&before.sealed.id) && saved.can_move_to(destination);
            if saved != *destination && !moves {
                let message = "Remove the existing credential before changing its destination";
                return Err(Refusal::given(message));
            }
            return Ok(());
        }
        let sql = format!(r#"SELECT count(*) FROM "vault_credentials" WHERE {HELD}"#);
        let row = db.first(&sql, &[&vault.user_id, &vault.space_id]).await?;
        let count: Option<i64> = row.map(|row| row.try_get(0)).transpose()?;
        if count >= Some(MOST) {
            return Err(Refusal::Full);
        }
        Ok(())
    }

    /// A saved value, or nothing when nobody can read it any more. When it may be readable later,
    /// a save that depends on it waits.
    async fn read_saved(&self, saved: &Sealed) -> Result<Option<String>, Refusal> {
        match saved.open(self.scope.call).await {
            Ok(value) => Ok(Some(value)),
            Err(Unopened::Lost(_)) => Ok(None),
            Err(Unopened::Unknown(_)) => {
                let message = "The saved login could not be read. Try again.";
                Err(Refusal::Later(message))
            }
        }
    }

    /// Refuses a login of an import when one for the same site and username is saved.
    async fn check_repeats(
        &self,
        db: &impl Queries,
        vault: &Vault,
        origin: &str,
        username: Option<&str>,
    ) -> Result<(), Refusal> {
        let (Some(import), Some(username)) = (self.import, username) else {
            return Ok(());
        };
        let services = &self.scope.call.services;
        // A login that is also on this site fills here too, so it counts.
        let sql = format!(
            r#"SELECT {SEALED}, "auth" FROM "vault_credentials"
            WHERE {HELD} AND ("origin" = $3 OR $3 = ANY("alsoOn"))"#
        );
        let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &origin];
        for row in db.rows(&sql, &params).await? {
            let auth = destination::auth(services, &row.try_get::<_, serde_json::Value>(4)?.into());
            if auth.as_ref().map(kind) != Some("login") {
                continue;
            }
            let saved = Sealed::read(&row)?;
            let known = (saved.id.clone(), saved.stored.clone());
            let read = hold(&import.usernames).get(&known).cloned();
            let saved = match read {
                Some(name) => name,
                None => {
                    // One nobody can read cannot be told apart from this login, so it does not count.
                    let value = self.read_saved(&saved).await?;
                    let login = value.map(|value| values::login(&services.contract, &value));
                    let Some(Ok(login)) = login else {
                        continue;
                    };
                    let name = values::username(&login).unwrap_or_default().to_owned();
                    hold(&import.usernames).insert(known, name.clone());
                    name
                }
            };
            if js::trim(&saved) == js::trim(username) {
                return Err(Refusal::Repeat);
            }
        }
        Ok(())
    }

    /// Refuses an item for a bot that may not use the one saved under the name.
    async fn check_hidden(&self, db: &impl Queries, vault: &Vault) -> Result<(), Refusal> {
        let Some(asked) = self.asked else {
            return Ok(());
        };
        let sql = format!(
            r#"SELECT item."policy" = 'off' FROM "vault_credentials" AS item WHERE {HELD} AND "name" = $3
                AND (item."policy" = 'off' OR EXISTS (SELECT 1 FROM "vault_credential_limits" AS held
                        WHERE held."credentialId" = item."id" AND held."spaceId" = $4)
                    AND NOT EXISTS (SELECT 1 FROM "vault_credential_bots" AS chosen
                        WHERE chosen."credentialId" = item."id" AND chosen."botId" = $5))"#
        );
        let space = &self.scope.call.actor.space_id;
        let params: [&dyn Param; 5] = [
            &vault.user_id,
            &vault.space_id,
            &self.place.name,
            space,
            &asked.bot,
        ];
        let Some(hidden) = db.first(&sql, &params).await? else {
            return Ok(());
        };
        Err(Refusal::given(match hidden.try_get(0)? {
            true => "This item is blocked for bots. Allow it in the Vault, or dismiss the request.",
            false => {
                "This bot can't use this item. Change it in the Vault, or dismiss the request."
            }
        }))
    }

    /// Whether a bot's card moves the saved login to another site.
    fn moves(&self, before: Option<&Before>, destination: &Destination) -> Result<bool, Refusal> {
        let Some(before) = before.filter(|_| self.asked.is_some()) else {
            return Ok(false);
        };
        let services = &self.scope.call.services;
        let saved = Destination::new(services, &before.name, &before.origin, &before.auth)?;
        Ok(saved.origin != destination.origin)
    }

    /// Checks and seals the value before anything is locked, since a key takes a while to make.
    pub async fn prepare(&self) -> Result<Prepared, Refusal> {
        let call = self.scope.call;
        let contract = &call.services.contract;
        if self.value.is_empty() || js::length(self.value) > LONGEST {
            return Err(Refusal::given("Invalid credential length"));
        }
        let Place { name, origin, auth } = self.place;
        let destination = Destination::new(&call.services, name, origin, auth)?;
        let kind = destination.kind();
        self.labels
            .check(self.scope, Some(kind), &destination.origin)?;
        let mut value = match self.provided {
            Some(_) => self.value.to_owned(),
            None => values::canonical(contract, kind, self.value)?,
        };
        if !matches!(kind, "login" | "card" | "contact") {
            destination.check_carries(&value)?;
        }
        self.scope.check_in_use(&call.db).await?;
        let vault = self.scope.vault(&call.db).await?;
        let before = self.before(&call.db, &vault, "").await?;
        self.check_hidden(&call.db, &vault).await?;
        let moves = self.moves(before.as_ref(), &destination)?;
        let login = kind == "login";
        let login = login
            .then(|| values::login(contract, &value).ok())
            .flatten();
        let username = login.as_ref();
        let username = username.map(|login| values::username(login).unwrap_or_default().to_owned());
        self.check_repeats(&call.db, &vault, &destination.origin, username.as_deref())
            .await?;
        self.check(&call.db, &vault, &destination, before.as_ref())
            .await?;
        let mut keeps_key = false;
        if let (Some(mut login), Some(before)) = (login, &before) {
            let saved = self.read_saved(&before.sealed).await?;
            let is_external = saved.as_deref().is_some_and(values::is_external);
            if is_external != self.provided.is_some() {
                return Err(Refusal::given(match is_external {
                    true => {
                        "This login fills from a credential provider. Change it in its settings."
                    }
                    false => "A credential with this name already exists.",
                }));
            }
            // A login saved without its authenticator key keeps the saved one; an empty key removes it.
            let given: Value = js::parse_json(self.value).unwrap_or_default();
            keeps_key = self.provided.is_none()
                && !moves
                && !given.as_object().is_some_and(|given| given.contains("otp"));
            let saved = saved.and_then(|saved| values::login(contract, &saved).ok());
            let key = saved.filter(|_| keeps_key);
            if let Some(key) = key.as_ref().map(|saved| saved.at("otp"))
                && key.is_truthy()
                && let Value::Object(login) = &mut login
            {
                login.insert("otp", key.clone());
                value = values::login_text(contract, &login.clone().into())?;
            }
        }
        let id = match &before {
            Some(before) => before.sealed.id.clone(),
            None => hex::encode(random::bytes::<12>()?),
        };
        let ciphertext = values::seal(call, &vault, &id, &value).await?;
        Ok(Prepared {
            vault,
            destination,
            before,
            keeps_key,
            username,
            id,
            ciphertext,
        })
    }

    /// Another command item read from the same variable.
    async fn check_variable(&self, tx: &Transaction, prepared: &Prepared) -> Result<(), Refusal> {
        if prepared.destination.kind() != "command" {
            return Ok(());
        }
        let exported = variable(self.place.name);
        let sql = format!(
            r#"SELECT "name" FROM "vault_credentials"
            WHERE {HELD} AND "auth"->>'type' = 'command' AND "name" <> $3"#
        );
        let Vault { user_id, space_id } = &prepared.vault;
        let params: [&dyn Param; 3] = [user_id, space_id, &self.place.name];
        for row in tx.rows(&sql, &params).await? {
            let other: &str = row.try_get(0)?;
            if variable(other) == exported {
                return Err(Refusal::Given(format!(
                    "Invalid credential destination — name: {other} is already exported as ${exported}"
                )));
            }
        }
        Ok(())
    }

    pub async fn write(&self, tx: &Transaction, prepared: &Prepared) -> Result<Saved, Refusal> {
        let Prepared {
            vault,
            destination,
            before,
            ..
        } = prepared;
        self.scope.lock(tx).await?;
        if let Some(expected) = self.import.and_then(|import| import.expected)
            && Scope::new(self.scope.call, None).holder(tx).await? != expected
        {
            return Err(Refusal::Later(CHANGED));
        }
        self.scope.check_in_use(tx).await?;
        if self.scope.vault(tx).await? != *vault {
            return Err(Refusal::Lost(CHANGED));
        }
        let now = self.before(tx, vault, " FOR UPDATE").await?;
        self.check_hidden(tx, vault).await?;
        let username = prepared.username.as_deref();
        self.check_repeats(tx, vault, &destination.origin, username)
            .await?;
        self.check(tx, vault, destination, now.as_ref()).await?;
        self.check_variable(tx, prepared).await?;
        let stands = match (&now, before) {
            (None, None) => true,
            (Some(now), Some(before)) => {
                let (now, before) = (&now.sealed, &before.sealed);
                now.id == before.id
                    && key_id(&now.stored) == key_id(&before.stored)
                    && (!prepared.keeps_key || now.stored == before.stored)
            }
            _ => false,
        };
        if !stands {
            return Err(Refusal::Lost(OVERTAKEN));
        }
        let (id, at) = (&prepared.id, Timestamp::now());
        let kind = Some(destination.kind());
        let labels = self.labels.check(self.scope, kind, &destination.origin)?;
        let Checked {
            title,
            note,
            policy,
            mut also_on,
        } = labels;
        // A card shows neither the codes nor the other sites of a login, which were for its old site.
        if self.moves(now.as_ref(), destination)? {
            also_on = Some(Vec::new());
        }
        let stays_stopped = self.asked.is_some();
        let row = if now.is_some() {
            // The owner's own save may carry a mended key, so its codes are typed again.
            let sql = r#"UPDATE "vault_credentials" SET "origin" = $2, "ciphertext" = $3,
                    "codesStoppedAt" = CASE WHEN $9 THEN "codesStoppedAt" END,
                    "title" = coalesce($4, "title"), "note" = coalesce($5, "note"), "policy" = coalesce($6, "policy"),
                    "alsoOn" = coalesce($7, array_remove("alsoOn", $2)), "updatedAt" = $8
                WHERE "id" = $1 RETURNING "createdAt", "updatedAt""#;
            let params: [&dyn Param; 9] = [
                id,
                &destination.origin,
                &prepared.ciphertext,
                &title,
                &note,
                &policy,
                &also_on,
                &at,
                &stays_stopped,
            ];
            tx.first(sql, &params).await?
        } else {
            let sql = r#"INSERT INTO "vault_credentials" ("id", "userId", "spaceId", "name", "origin", "auth",
                    "ciphertext", "title", "note", "policy", "alsoOn", "createdAt", "updatedAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, ''), coalesce($9, ''), coalesce($10, 'allow'),
                    coalesce($11, '{}'), $12, $12)
                RETURNING "createdAt", "updatedAt""#;
            let auth = serde_json::Value::from(destination.auth.clone());
            let params: [&dyn Param; 12] = [
                id,
                &vault.user_id,
                &vault.space_id,
                &destination.name,
                &destination.origin,
                &auth,
                &prepared.ciphertext,
                &title,
                &note,
                &policy,
                &also_on,
                &at,
            ];
            tx.first(sql, &params).await?
        };
        let row = row.ok_or(Refusal::Lost(OVERTAKEN))?;
        let saved = Saved {
            created: row.try_get(0)?,
            updated: row.try_get(1)?,
        };
        choose(tx, self.scope, &prepared.id, &self.labels.bots).await?;
        if let (Some(import), Some(username)) = (self.import, username) {
            let known = (prepared.id.clone(), prepared.ciphertext.clone());
            hold(&import.usernames).insert(known, username.to_owned());
        }
        Ok(saved)
    }
}

/// Saves a new item under a name made from its title. It never replaces an item: when another save
/// took the name a moment earlier, it takes the next one.
pub async fn create(
    scope: &Scope<'_>,
    title: &str,
    place: Place<'_>,
    value: &str,
    labels: &Labels<'_>,
    import: Option<&Import>,
) -> Result<String, Refusal> {
    let mut naming = 1;
    loop {
        let name = new_name(scope, title, kind(place.auth)).await?;
        let place = Place {
            name: &name,
            ..place
        };
        let save = Save {
            scope,
            place,
            value,
            labels,
            new: true,
            import,
            asked: None,
            provided: None,
        };
        match save.store().await {
            Ok(_) => return Ok(name),
            Err(Refusal::Taken) if naming < NAMINGS => naming += 1,
            Err(refusal) => return Err(refusal),
        }
    }
}

/// Saves an item as its owner gave it. One without a name is new. One saved under the name keeps its
/// value when none is given, so that its labels can change alone.
pub async fn put(
    scope: &Scope<'_>,
    place: Place<'_>,
    value: Option<&str>,
    labels: &Labels<'_>,
) -> Result<Value, Refusal> {
    let Some(value) = value else {
        if place.name.is_empty() {
            return Err(Refusal::given("A new item needs its value"));
        }
        relabel(scope, place.name, labels).await?;
        return Ok(one(scope, place.name).await?);
    };
    // The address of a page is saved as its site. One with a username or password is left as typed,
    // so that the rules for a site refuse it and the person can fix it.
    let site = page_site(place.origin);
    let at_site = Place {
        origin: site.as_deref().unwrap_or(place.origin),
        ..place
    };
    if !place.name.is_empty() {
        let save = Save {
            scope,
            place: at_site,
            value,
            labels,
            new: false,
            import: None,
            asked: None,
            provided: None,
        };
        save.store().await?;
        return Ok(one(scope, place.name).await?);
    }
    let contract = &scope.call.services.contract;
    let title = match labels.title.filter(|title| !title.is_empty()) {
        Some(title) => title.to_owned(),
        None => default_title(contract, place.origin, kind(place.auth), value)?,
    };
    let name = create(scope, &title, at_site, value, labels, None).await?;
    Ok(one(scope, &name).await?)
}
