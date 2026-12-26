//! Which model runs for a member, and on whose connection. Mirrors `appliedModelRole` in
//! `packages/db/src/models/model-roles.ts`, `model-credentials.ts` beside it, and the selecting half
//! of `packages/adapters/src/models/{model-roles,model-selection}.ts`.

pub mod access;
pub mod bot;
pub mod catalog;
pub mod default;
pub mod deployment;
pub mod disconnect;
pub mod display;
pub mod entry;
pub mod listing;
pub mod live;
pub mod media;
pub mod offer;
pub mod outside;
mod pins;
pub mod plans;
pub mod probe;
pub mod reads;
pub mod refresh;
pub mod review;
pub mod roles;
pub mod secret;
pub mod server;
pub mod settings;
pub mod setup;

use std::cmp::Reverse;
use std::collections::HashMap;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::organizations::{GUEST, owned_by};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::overrides::{Holder, Setting};
use catalog::{COMPATIBLE, canonical, stored, usable};
use reads::Reads;
use secret::{SERVER, Stored, THINKING, enabled, kind};

/// A model picked for a purpose.
#[derive(Clone)]
pub struct Choice {
    pub provider: String,
    pub model: String,
    /// How much it thinks, where that was chosen too.
    pub thinking: Option<String>,
    /// The connection it is bound to.
    pub credential: Option<String>,
    /// What is bought when it runs on credits.
    pub offering: Option<String>,
}

impl Choice {
    pub fn of(provider: &str, model: &str) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            thinking: None,
            credential: None,
            offering: None,
        }
    }
}

/// The models of one purpose: the one that runs, and those that take over in order.
#[derive(Default)]
pub struct Role {
    pub primary: Option<Choice>,
    pub backups: Vec<Choice>,
}

/// A member's connection to a provider.
#[derive(Clone)]
pub struct Connection {
    pub id: String,
    pub provider: String,
    pub secret_id: String,
    /// The model it was last saved with.
    pub default_model: Option<String>,
    /// Whether that model takes pictures, for connections from before models said so themselves.
    pub sees: bool,
}

/// The main model a member chose.
pub struct Main {
    pub provider: String,
    pub model: String,
    pub thinking: Option<String>,
    /// The member's connection that serves it.
    pub connection: Option<Connection>,
    /// Whether one of the organization's serves it.
    pub organization: bool,
}

/// Whether the member `$2` may use connections of their own in the Space `$1`: one of their
/// organizations allows it, and the Space is that organization's.
const OWN_ALLOWED: &str = r#"EXISTS (SELECT 1 FROM "member"
    JOIN "organization" ON "organization"."id" = "member"."organizationId"
    JOIN "spaces" ON "spaces"."organizationId" = "organization"."id"
    WHERE "member"."userId" = $2 AND "organization"."allowPersonalModels" AND "spaces"."id" = $1)"#;

/// The models the member picked for a purpose, as they apply in the Space. Those on a connection
/// that the organization does not allow here are kept, but not in use.
pub async fn role(
    db: &impl Queries,
    actor: &Actor,
    purpose: &str,
    asked: Option<Holder>,
) -> Result<Role, Error> {
    let holder = Holder::in_use(db, actor, Setting::Models, asked).await?;
    role_in(db, actor, purpose, holder, true).await
}

/// The models picked for a purpose in one copy of the settings, or only those in use here.
async fn role_in(
    db: &impl Queries,
    actor: &Actor,
    purpose: &str,
    holder: Holder,
    in_use: bool,
) -> Result<Role, Error> {
    let (table, own) = rows_of(holder);
    // Both ids are always named, so that every form of the statement takes the same.
    let sql = format!(
        r#"SELECT "position", "provider", "modelId", "credentialId", "creditOfferingId",
            "thinkingLevel" FROM "{table}"
        WHERE "userId" = $2 AND {own} AND "role" = $3
            AND (NOT $4 OR "credentialId" IS NULL OR {OWN_ALLOWED})
        ORDER BY "position""#
    );
    let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, &purpose, &in_use];
    let mut role = Role::default();
    let given = |id: Option<String>| id.filter(|id| !id.is_empty());
    for row in db.rows(&sql, &params).await? {
        let choice = Choice {
            provider: row.try_get(1)?,
            model: row.try_get(2)?,
            thinking: given(row.try_get(5)?).filter(|level| THINKING.contains(&level.as_str())),
            credential: given(row.try_get(3)?),
            offering: given(row.try_get(4)?),
        };
        match row.try_get::<_, i32>(0)? {
            0 => role.primary = Some(choice),
            position if position > 0 => role.backups.push(choice),
            _ => {}
        }
    }
    Ok(role)
}

/// The table of one copy of the settings, and which of its rows are the Space `$1`'s.
fn rows_of(holder: Holder) -> (&'static str, &'static str) {
    match holder {
        Holder::Account => ("user_model_role_choices", "$1::text IS NOT NULL"),
        Holder::Space => ("space_model_role_choices", r#""spaceId" = $1"#),
    }
}

const CONNECTION: &str = r#"SELECT credential."id", credential."secretId", preference."modelId",
        preference."updatedAt", credential."updatedAt", credential."createdAt",
        credential."provider", credential."supportsImages"
    FROM "user_model_credentials" AS credential LEFT JOIN "user_model_preferences" AS preference
        ON preference."credentialId" = credential."id" AND preference."userId" = $2
    WHERE credential."userId" = $2 AND "#;

/// A connection with what orders it.
struct Listed {
    connection: Connection,
    /// The model it was last saved with, as it is stored, and when.
    preference: Option<(Option<String>, Timestamp)>,
    updated: Timestamp,
    created: Timestamp,
}

impl Listed {
    fn read(row: &Row) -> Result<Self, Error> {
        let model: Option<String> = row.try_get(2)?;
        let saved: Option<Timestamp> = row.try_get(3)?;
        Ok(Self {
            connection: Connection {
                id: row.try_get(0)?,
                secret_id: row.try_get(1)?,
                default_model: usable(model.as_deref()).map(str::to_owned),
                provider: row.try_get(6)?,
                sees: row.try_get(7)?,
            },
            preference: saved.map(|saved| (model, saved)),
            updated: row.try_get(4)?,
            created: row.try_get(5)?,
        })
    }
}

/// All of a member's connections to a provider, with those that may not be used here.
async fn every(db: &impl Queries, actor: &Actor, provider: &str) -> Result<Vec<Listed>, Error> {
    let sql = format!(r#"{CONNECTION}$1::text IS NOT NULL AND credential."provider" = ANY($3)"#);
    let names = owned(&stored(provider));
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &names];
    let rows = db.rows(&sql, &params).await?;
    rows.iter().map(Listed::read).collect()
}

/// Refuses to change a member's own connections where the Space's organization allows none.
async fn require_own(call: &Call) -> Result<(), Error> {
    let sql = r#"SELECT "allowPersonalModels" FROM "organization" JOIN "spaces"
        ON "spaces"."organizationId" = "organization"."id" WHERE "spaces"."id" = $1"#;
    let row = call.db.first(sql, &[&call.actor.space_id]).await?;
    if row.ok_or(Error::Missing)?.try_get(0)? {
        return Ok(());
    }
    let message = "Your organization doesn't allow personal model connections.";
    Err(ClientError::new(Kind::Forbidden, message).into())
}

/// Reads members' connections and what is in them.
pub struct Connections<'a, Q> {
    call: &'a Call,
    db: &'a Q,
    actor: &'a Actor,
    /// What is already known of what is in them, by the secret's id.
    details: Option<&'a HashMap<String, Stored>>,
    /// Opens each secret once for everything the request asks.
    reads: Option<&'a Reads<'a>>,
}

impl<'a, Q> Connections<'a, Q> {
    pub fn new(call: &'a Call, db: &'a Q) -> Self {
        Self {
            call,
            db,
            actor: &call.actor,
            details: None,
            reads: None,
        }
    }

    /// Opens no secret again that the request already read.
    pub fn sharing(reads: &'a Reads<'a>, db: &'a Q) -> Self {
        Self {
            reads: Some(reads),
            ..Self::new(reads.call, db)
        }
    }

    /// Chooses by what settings show of each connection, without opening any.
    pub fn showing(call: &'a Call, db: &'a Q, details: &'a HashMap<String, Stored>) -> Self {
        Self {
            details: Some(details),
            ..Self::new(call, db)
        }
    }
}

impl<Q: Queries> Connections<'_, Q> {
    /// One connection. `provider` leaves out one to another provider.
    pub async fn by_id(
        &self,
        id: &str,
        provider: Option<&str>,
    ) -> Result<Option<Connection>, Error> {
        let sql = format!(
            r#"{CONNECTION}{OWN_ALLOWED} AND credential."id" = $3
                AND ($4::text[] IS NULL OR credential."provider" = ANY($4))"#
        );
        let names = provider.map(|provider| owned(&stored(provider)));
        let Actor { space_id, user_id } = self.actor;
        let params: [&dyn Param; 4] = [space_id, user_id, &id, &names];
        let row = self.db.first(&sql, &params).await?;
        let listed = row.as_ref().map(Listed::read).transpose()?;
        Ok(listed.map(|listed| listed.connection))
    }

    /// All a member may use in the Space.
    async fn all(&self) -> Result<Vec<Listed>, Error> {
        let sql = format!("{CONNECTION}{OWN_ALLOWED}");
        let Actor { space_id, user_id } = self.actor;
        let rows = self.db.rows(&sql, &[space_id, user_id]).await?;
        rows.iter().map(Listed::read).collect()
    }

    /// The providers that one of them connects.
    pub async fn providers(&self) -> Result<Vec<String>, Error> {
        let all = self.all().await?.into_iter();
        let providers = all.map(|listed| canonical(&listed.connection.provider).to_owned());
        Ok(providers.collect())
    }

    async fn of_provider(&self, provider: &str) -> Result<Vec<Listed>, Error> {
        let sql = format!(r#"{CONNECTION}{OWN_ALLOWED} AND credential."provider" = ANY($3)"#);
        let Actor { space_id, user_id } = self.actor;
        let names = owned(&stored(provider));
        let params: [&dyn Param; 3] = [space_id, user_id, &names];
        let rows = self.db.rows(&sql, &params).await?;
        rows.iter().map(Listed::read).collect()
    }

    /// The connection a model of this provider runs on: the one last saved with that model, then
    /// the one last saved with any, then the newest.
    pub async fn choose(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Result<Option<Connection>, Error> {
        let mut all = self.of_provider(provider).await?;
        Ok(chosen(&all, usable(model)).map(|index| all.swap_remove(index).connection))
    }

    /// The connection that serves a chosen model. A custom server's can also be another one that
    /// says it has the model.
    pub async fn serving(&self, choice: &Choice) -> Result<Option<Connection>, Error> {
        let provider = &choice.provider;
        if let Some(id) = &choice.credential {
            return self.by_id(id, Some(provider)).await;
        }
        let model = usable(Some(&choice.model));
        let (Some(id), COMPATIBLE) = (model, provider.as_str()) else {
            return self.choose(provider, model).await;
        };
        let mut all = self.of_provider(provider).await?;
        let Some(index) = chosen(&all, Some(id)) else {
            return Ok(None);
        };
        let best = all.swap_remove(index).connection;
        if best.default_model.as_deref() == Some(id) {
            return Ok(Some(best));
        }
        let has = |models: &Option<Vec<String>>| {
            let models = models.as_ref();
            models.is_some_and(|models| models.iter().any(|model| model == id))
        };
        if has(&self.models_of(&best).await?) {
            return Ok(Some(best));
        }
        all.sort_by_key(newest);
        let mut other = None;
        for listed in all {
            let connection = listed.connection;
            // Every one is read, so that the log says who read what as it always did.
            let found = has(&self.models_of(&connection).await?);
            if found && other.is_none() {
                other = Some(connection);
            }
        }
        Ok(Some(other.unwrap_or(best)))
    }

    /// The models a custom server's connection says it has; nothing where it does not say. One that
    /// cannot be read has none.
    async fn models_of(&self, connection: &Connection) -> Result<Option<Vec<String>>, Error> {
        let id = &connection.secret_id;
        let of = |stored: &Stored| match kind(stored) {
            SERVER => enabled(stored),
            _ => Some(Vec::new()),
        };
        let none = Ok(Some(Vec::new()));
        if let Some(details) = self.details {
            return details.get(id).map_or(none, |stored| Ok(of(stored)));
        }
        let stored = match self.reads {
            Some(reads) => reads.stored(id).await?,
            None => Reads::new(self.call).stored(id).await?,
        };
        stored.map_or(none, |stored| Ok(of(&stored)))
    }

    /// The main model the member chose: the organization's connection they picked for this Space,
    /// or else what they set for the purpose.
    pub async fn main(&self, asked: Option<Holder>) -> Result<Option<Main>, Error> {
        // An organization's connection is picked for one Space at a time.
        if asked != Some(Holder::Account)
            && let Some(main) = self.of_organization().await?
        {
            return Ok(Some(main));
        }
        let role = role(self.db, self.actor, "main", asked).await?;
        let Some(choice) = role.primary else {
            return Ok(None);
        };
        let connection = match &choice.offering {
            Some(_) => None,
            None => self.serving(&choice).await?,
        };
        Ok(Some(Main {
            provider: choice.provider,
            model: choice.model,
            thinking: choice.thinking,
            connection,
            organization: false,
        }))
    }

    async fn of_organization(&self) -> Result<Option<Main>, Error> {
        let sql = r#"SELECT "organizationModelProvider", "organizationModelId" FROM "space_members"
            WHERE "spaceId" = $1 AND "userId" = $2 AND "organizationModelConnectionId" <> ''
                AND "organizationModelProvider" <> '' AND "organizationModelId" <> ''"#;
        let Actor { space_id, user_id } = self.actor;
        let Some(row) = self.db.first(sql, &[space_id, user_id]).await? else {
            return Ok(None);
        };
        Ok(Some(Main {
            provider: row.try_get(0)?,
            model: row.try_get(1)?,
            thinking: None,
            connection: None,
            organization: true,
        }))
    }
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn newest(listed: &Listed) -> Reverse<(Timestamp, Timestamp, String)> {
    let id = listed.connection.id.clone();
    Reverse((listed.updated, listed.created, id))
}

fn chosen(all: &[Listed], model: Option<&str>) -> Option<usize> {
    let saved = all.iter().enumerate().filter_map(|(index, listed)| {
        let (id, saved) = listed.preference.as_ref()?;
        Some((index, id.as_deref(), (*saved, &listed.connection.id)))
    });
    let mut saved: Vec<_> = saved.collect();
    saved.sort_by_key(|(_, _, order)| Reverse(*order));
    let same = saved
        .iter()
        .find(|(_, id, _)| model.is_some() && *id == model);
    if let Some((index, ..)) = same.or_else(|| saved.first()) {
        return Some(*index);
    }
    let listed = all.iter().enumerate();
    listed
        .min_by_key(|(_, listed)| newest(listed))
        .map(|(index, _)| index)
}

/// Whether the member's organization still has credits for models of the provider this server pays
/// for, and the member connected none of their own.
pub async fn has_credits(
    db: &impl Queries,
    actor: &Actor,
    models: &deployment::Models,
    provider: &str,
) -> Result<bool, Error> {
    if !models.configured || models.provider != provider {
        return Ok(false);
    }
    let Actor { space_id, user_id } = actor;
    let sql = r#"SELECT member."role", space."organizationId" FROM "spaces" AS space
        JOIN "member" AS member ON member."organizationId" = space."organizationId"
        WHERE space."id" = $1 AND member."userId" = $2"#;
    let Some(row) = db.first(sql, &[space_id, user_id]).await? else {
        return Ok(false);
    };
    let mut payer: String = row.try_get(1)?;
    if row.try_get::<_, &str>(0)? == GUEST {
        // A guest is paid for by their own organization, not by who shares the Space.
        payer = owned_by(db, user_id).await?.ok_or(Error::Missing)?;
    }
    let sql = r#"SELECT 1 FROM "model_credit_accounts" WHERE "organizationId" = $1
        AND ("mode" = 'credits' OR "balanceMicros" > 0)"#;
    if db.first(sql, &[&payer]).await?.is_none() {
        return Ok(false);
    }
    let sql = format!(
        r#"SELECT 1 FROM "user_model_credentials" WHERE "userId" = $2 AND "provider" = ANY($3) AND {OWN_ALLOWED}"#
    );
    let names = owned(&stored(provider));
    let params: [&dyn Param; 3] = [space_id, user_id, &names];
    Ok(db.first(&sql, &params).await?.is_none())
}
