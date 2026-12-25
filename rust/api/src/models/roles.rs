//! The models a member picks for each purpose: what runs, what may be picked, and saving it.
//! Mirrors `packages/db/src/models/model-roles.ts` with `validateRoleChoices`, `deploymentDefault`
//! and `withImageInput` in `apps/api/src/routes/context.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, trim};
use rakazo_db::query::{Isolation, Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::Param;

use super::catalog::{self, CODEX, COMPATIBLE, canonical, usable};
use super::deployment::{Settings, review_model};
use super::display::secret;
use super::offer::{Purpose, for_purpose, is_on_a_computer, offered, serves_one};
use super::reads::Reads;
use super::secret::{CLI, SERVER, SIGNED_IN, Stored, enabled, field, kind, texts};
use super::server::Server;
use super::{Choice, Connection, Connections, Role, access::Mode, role, role_in, rows_of};
use crate::auth::session::Actor;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::overrides::{Holder, Setting, lock_settings};

pub(super) const NOT_CONNECTED: &str = "Connect that model provider first";
pub(super) const UNKNOWN: &str = "Unknown model for that provider";
const NOT_HERE: &str = "That model is not available for this connection";
pub(super) const NOT_ALLOWED: &str = "This model provider is not allowed on this server.";
const TAKEN: &str = "This model is already in the list.";

impl Choice {
    pub fn read(input: &Value) -> Self {
        let text = |name: &str| input.at(name).as_str().unwrap_or_default().to_owned();
        let given = |name: &str| Some(text(name)).filter(|text| !text.is_empty());
        Self {
            provider: text("provider"),
            model: text("modelId"),
            thinking: given("thinkingLevel"),
            credential: given("credentialId"),
            offering: given("creditOfferingId"),
        }
    }

    pub fn shown(&self) -> Object {
        let model = [
            ("provider", self.provider.as_str()),
            ("modelId", &self.model),
        ];
        let mut shown = Object::from_iter(model);
        for (name, value) in [
            ("thinkingLevel", &self.thinking),
            ("creditOfferingId", &self.offering),
            ("credentialId", &self.credential),
        ] {
            if let Some(value) = value {
                shown.insert(name, value.as_str());
            }
        }
        shown
    }

    /// Whether both are the same model, whoever pays for it.
    pub fn is_model(&self, other: &Self) -> bool {
        canonical(&self.provider) == canonical(&other.provider) && self.model == other.model
    }

    /// Names the model with what pays for it, as clients do.
    fn key(&self) -> String {
        let bought = self.offering.as_ref().map(|id| format!("credits:{id}"));
        let payer = bought.or_else(|| self.credential.clone());
        let parts = [Some(canonical(&self.provider)), Some(&self.model)];
        let parts = parts.into_iter().chain([payer.as_deref()]);
        json_text(&Value::Array(parts.map(Value::from).collect()))
    }

    /// Whether a list that has the others can also have this one.
    fn fits(&self, others: &[&Self]) -> bool {
        let unpaid = |other: &Self| other.credential.is_none() && other.offering.is_none();
        !others
            .iter()
            .any(|other| other.key() == self.key() || unpaid(other) && self.is_model(other))
    }
}

/// A choice as it was asked for.
#[derive(Clone)]
pub struct Wanted {
    pub choice: Choice,
    /// Whether it leaves out how much the model thinks, which then stays as it is.
    keeps_thinking: bool,
}

impl Wanted {
    pub fn read(input: &Value) -> Self {
        Self {
            choice: Choice::read(input),
            keeps_thinking: input.at("thinkingLevel").is_undefined(),
        }
    }

    pub fn list(input: &Value) -> Option<Vec<Self>> {
        Some(input.as_array()?.iter().map(Self::read).collect())
    }

    /// One that also says how much the model thinks where it names no level.
    pub fn whole(choice: Choice) -> Self {
        Self {
            choice,
            keeps_thinking: false,
        }
    }

    /// One that keeps what is saved of the same model where it says nothing of it itself.
    pub fn new(choice: Choice) -> Self {
        Self {
            keeps_thinking: choice.thinking.is_none(),
            choice,
        }
    }
}

/// What to change of the models of one purpose. What is not named stays.
#[derive(Default)]
pub struct Patch {
    /// The model that runs, or nothing for this server's.
    pub primary: Option<Option<Wanted>>,
    pub backups: Option<Vec<Wanted>>,
    /// One backup to put another in the place of, by its key.
    pub replaced: Option<(String, Wanted)>,
}

pub(super) fn conflict(message: &str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

/// The models a purpose has after a change. `stored` are all of them, `current` those in use in
/// this Space, which are all that the member sees and edits.
fn changed(stored: Role, current: Role, patch: &Patch) -> Result<Role, Error> {
    let saved: Vec<&Choice> = current.primary.iter().chain(&current.backups).collect();
    let mut backups: Vec<Wanted> = match &patch.backups {
        Some(backups) => backups.clone(),
        None => current.backups.iter().cloned().map(Wanted::new).collect(),
    };
    let mut place = None;
    if let Some((key, wanted)) = &patch.replaced {
        let kept = &current.backups;
        let Some(found) = kept.iter().position(|backup| backup.key() == *key) else {
            return Err(conflict("This fallback changed. Open the picker again."));
        };
        let others = kept.iter().enumerate().filter(|(at, _)| *at != found);
        let others = others.map(|(_, backup)| backup);
        let others: Vec<&Choice> = current.primary.iter().chain(others).collect();
        if wanted.choice.key() == *key || !wanted.choice.fits(&others) {
            return Err(conflict(TAKEN));
        }
        backups = kept.iter().cloned().map(Wanted::new).collect();
        if let Some(backup) = backups.get_mut(found) {
            *backup = wanted.clone();
        }
        place = Some(found);
    }
    let complete = |wanted: &Wanted, keeps_payer: bool| {
        let mut choice = wanted.choice.clone();
        let mut same = saved.iter().filter(|saved| saved.is_model(&wanted.choice));
        if wanted.keeps_thinking {
            // The same row first, then the same model on another connection.
            let key = choice.key();
            let row = saved.iter().find(|saved| saved.key() == key);
            let row = row.or_else(|| same.clone().next());
            choice.thinking = row.and_then(|row| row.thinking.clone());
        }
        // Apps from before connections name none. The model then stays on the only one it had.
        if choice.offering.is_some() {
            choice.credential = None;
        } else if choice.credential.is_none()
            && keeps_payer
            && let (Some(only), None) = (same.next(), same.next())
        {
            choice.credential = only.credential.clone();
        }
        choice.provider = canonical(&choice.provider).into();
        choice
    };
    let primary = match &patch.primary {
        None => current.primary.clone(),
        Some(wanted) => wanted.as_ref().map(|wanted| complete(wanted, true)),
    };
    // What runs first anyway would never take over.
    let mut keys: Vec<String> = primary.iter().map(Choice::key).collect();
    let mut kept = Vec::new();
    for (at, wanted) in backups.iter().enumerate() {
        let choice = complete(wanted, place != Some(at));
        let key = choice.key();
        if !keys.contains(&key) {
            keys.push(key);
            kept.push(choice);
        }
    }
    // Those of other Spaces' connections stay where they are.
    for (at, hidden) in stored.backups.into_iter().enumerate() {
        let shown = current.backups.iter();
        let key = hidden.key();
        if hidden.credential.is_some() && !shown.map(Choice::key).any(|shown| shown == key) {
            kept.insert(at.min(kept.len()), hidden);
        }
    }
    let primary = match patch.primary {
        None => stored.primary,
        Some(_) => primary,
    };
    Ok(Role {
        primary,
        backups: kept,
    })
}

/// Saves the models of one purpose in one copy of the settings.
pub(super) async fn write(
    tx: &Transaction,
    actor: &Actor,
    purpose: &str,
    holder: Holder,
    patch: &Patch,
) -> Result<Role, Error> {
    let stored = role_in(tx, actor, purpose, holder, false).await?;
    let current = role_in(tx, actor, purpose, holder, true).await?;
    let role = changed(stored, current, patch)?;
    let (table, own) = rows_of(holder);
    let user_id = &actor.user_id;
    let sql = format!(r#"DELETE FROM "{table}" WHERE "userId" = $2 AND {own} AND "role" = $3"#);
    let params: [&dyn Param; 3] = [&actor.space_id, user_id, &purpose];
    tx.execute(&sql, &params).await?;
    let (column, space) = match holder {
        Holder::Account => ("", ""),
        Holder::Space => (r#""spaceId", "#, "$9, "),
    };
    let sql = format!(
        r#"INSERT INTO "{table}" ({column}"userId", "role", "position", "provider", "modelId",
            "thinkingLevel", "credentialId", "creditOfferingId")
        VALUES ({space}$1, $2, $3, $4, $5, $6, $7, $8)"#
    );
    let first = usize::from(role.primary.is_none());
    for (at, choice) in role.primary.iter().chain(&role.backups).enumerate() {
        let position = i32::try_from(at + first).unwrap_or(i32::MAX);
        let mut params: Vec<&dyn Param> = vec![
            user_id,
            &purpose,
            &position,
            &choice.provider,
            &choice.model,
            &choice.thinking,
            &choice.credential,
            &choice.offering,
        ];
        if holder == Holder::Space {
            params.push(&actor.space_id);
        }
        tx.execute(&sql, &params).await?;
    }
    role_in(tx, actor, purpose, holder, true).await
}

/// Which copy of the settings a change is for.
#[derive(Clone, Copy)]
pub struct Place {
    /// The one the member named, or else the one in use.
    pub asked: Option<Holder>,
    /// Whether the Space's own must be in use by now.
    pub in_use: bool,
}

/// Changes the models of one purpose, and answers those in use after it.
pub async fn update(
    call: &Call,
    place: Place,
    purpose: &str,
    patch: &Patch,
) -> Result<Role, Error> {
    let options = Options {
        isolation: Isolation::ReadCommitted,
        ..Options::default()
    };
    retry_conflicts(|| update_once(call, place, purpose, patch, options)).await
}

async fn update_once(
    call: &Call,
    place: Place,
    purpose: &str,
    patch: &Patch,
    options: Options,
) -> Result<Role, Error> {
    let actor = &call.actor;
    let tx = call.db.begin(options).await?;
    lock_settings(&tx, actor).await?;
    let used = Holder::in_use(&tx, actor, Setting::Models, None).await?;
    let holder = place.asked.unwrap_or(used);
    if place.in_use && holder == Holder::Space && used != Holder::Space {
        return Err(conflict(
            "Turn on model customization for this Space before saving.",
        ));
    }
    // Every Space shares the account's list, so whoever saves it takes turns on the account.
    if holder == Holder::Account {
        let sql = r#"SELECT 1 FROM "user" WHERE "id" = $1 FOR UPDATE"#;
        let owner = tx.first(sql, &[&actor.user_id]).await?;
        owner.ok_or_else(|| Failure::new("Model settings owner not found"))?;
    }
    let role = write(&tx, actor, purpose, holder, patch).await?;
    // A main model chosen for what this Space runs takes the place of its organization's.
    if purpose == "main" && patch.primary.is_some() && holder == used {
        let system = tx.elevate("replace a Space's organization model").await?;
        let sql = r#"UPDATE "space_members" SET "organizationModelConnectionId" = NULL,
                "organizationModelProvider" = NULL, "organizationModelId" = NULL
            WHERE "spaceId" = $1 AND "userId" = $2 AND "organizationModelConnectionId" IS NOT NULL"#;
        let params: [&dyn Param; 2] = [&actor.space_id, &actor.user_id];
        system.execute(sql, &params).await?;
        system.restore().await?;
    }
    tx.commit().await?;
    Ok(role)
}

/// Refuses a model that a routine of the member could not run with.
pub async fn assert_runs(call: &Call, provider: &str, model: &str) -> Result<(), Error> {
    check_provider(call, provider)?;
    if let Some(program) = program(provider) {
        check_runs(call, program).await?;
    }
    let choice = Choice::of(provider, model);
    let connection = Connections::new(call, &call.db).serving(&choice).await?;
    let reads = Reads::new(call);
    let missing = lacks(&reads, connection.as_ref(), &choice, false, true).await?;
    missing.map_or(Ok(()), |message| Err(bad(message)))
}

/// Whether the connection has the model, as a message for its member where not. `pinned` says that
/// nothing else may run it, and `accounts` that a ChatGPT account may be asked.
pub(super) async fn lacks(
    reads: &Reads<'_>,
    connection: Option<&Connection>,
    choice: &Choice,
    pinned: bool,
    accounts: bool,
) -> Result<Option<&'static str>, Error> {
    let Some(connection) = connection else {
        return Ok(Some(NOT_CONNECTED));
    };
    let (provider, model) = (choice.provider.as_str(), choice.model.as_str());
    if usable(Some(model)).is_none() {
        return Ok(Some(UNKNOWN));
    }
    let (call, secret) = (reads.call, &connection.secret_id);
    let models = &call.services.site.models;
    let server = |stored| Server {
        models,
        stored,
        model: connection.default_model.as_deref(),
        sees: connection.sees,
    };
    if provider != COMPATIBLE {
        if models.catalog.has(provider, model)
            || reads.lists(secret, provider, model, accounts).await?
        {
            return Ok(None);
        }
        let stored = reads.stored(secret).await?;
        let stored = stored.filter(|stored| kind(stored) == CLI);
        let has = stored.is_some_and(|stored| {
            let default = connection.default_model.clone();
            let listed = enabled(&stored).unwrap_or_default();
            let mut ids = default.into_iter().chain(listed);
            ids.any(|id| usable(Some(&id)) == Some(trim(model)))
        });
        return Ok((!has).then_some(UNKNOWN));
    }
    let user_id = &call.actor.user_id;
    let sql = r#"SELECT 1 FROM "user_model_preferences" AS preference
        JOIN "user_model_credentials" AS credential ON credential."id" = preference."credentialId"
        WHERE preference."userId" = $1 AND preference."modelId" = $2 AND credential."userId" = $1
            AND credential."provider" = $3 AND ($4::text IS NULL OR credential."id" = $4)"#;
    let only = choice.credential.as_deref().filter(|_| pinned);
    let params: [&dyn Param; 4] = [user_id, &model, &provider, &only];
    if call.db.first(sql, &params).await?.is_some() {
        return Ok(None);
    }
    let Some(stored) = reads.stored(secret).await? else {
        return Ok(Some(UNKNOWN));
    };
    if kind(&stored) == SERVER && enabled(&stored).is_none() {
        return Ok(None);
    }
    let ids = server(&stored).enabled();
    let has = ids.iter().any(|id| id == trim(model));
    Ok((!has).then_some(UNKNOWN))
}

/// Whether a member's connection could check actions with the model right now.
async fn is_ready(call: &Call, choice: &Choice) -> Result<bool, Error> {
    let reads = &Reads::new(call);
    let connection = Connections::sharing(reads, &call.db)
        .serving(choice)
        .await?;
    let Some(connection) = connection else {
        return Ok(false);
    };
    let secret = &connection.secret_id;
    let Some(stored) = reads.stored(secret).await? else {
        return Ok(false);
    };
    if kind(&stored) == SIGNED_IN && field(&stored, "reconnectRequired").is_truthy() {
        return Ok(false);
    }
    if kind(&stored) == SERVER {
        let key = field(&stored, "apiKey").as_str().map(trim);
        let headers = field(&stored, "headers").as_object();
        let has_secret = key.is_some_and(|key| !key.is_empty())
            || headers.is_some_and(|headers| !headers.is_empty());
        let url = field(&stored, "baseUrl").as_str().unwrap_or_default();
        if !call.services.site.models.servers.allows(url, has_secret) {
            return Ok(false);
        }
    }
    if lacks(reads, Some(&connection), choice, false, true)
        .await?
        .is_some()
    {
        return Ok(false);
    }
    let may = reads
        .may_call(secret, &choice.provider, &choice.model)
        .await?;
    Ok(may == Some(true))
}

/// What runs for a member who picked nothing.
async fn usual(
    call: &Call,
    purpose: Purpose,
    asked: Option<Holder>,
) -> Result<Option<Choice>, Error> {
    let models = &call.services.site.models;
    match purpose {
        // Without one of its own, the main model works the screen.
        Purpose::Computer => Ok(None),
        Purpose::Main => {
            let settings = Settings::load(&call.db).await?;
            let runs = models.configured || settings.shared(models).is_some();
            Ok(settings.main(models).filter(|_| runs))
        }
        Purpose::Approval => {
            if let Some(checker) = &models.checker {
                let choice = Choice::of(&checker.provider, &checker.model);
                if checker.configured || is_ready(call, &choice).await? {
                    return Ok(Some(choice));
                }
            }
            // The small model of the member's main provider checks then.
            let main = Connections::new(call, &call.db).main(asked).await?;
            let small = main.and_then(|main| {
                let model = review_model(&main.provider)?;
                let mut choice = Choice::of(&main.provider, model);
                choice.credential = Some(main.connection?.id);
                Some(choice)
            });
            Ok(small)
        }
    }
}

/// Whether a model takes pictures on the connection it runs on. `said` is what the catalog says.
async fn sees(
    call: &Call,
    choice: &Choice,
    connection: Option<&Connection>,
    said: Option<bool>,
) -> Result<bool, Error> {
    let models = &call.services.site.models;
    let (provider, model) = (choice.provider.as_str(), choice.model.as_str());
    let answer = |said| models.catalog.sees(&models.servers, provider, model, said);
    if said.is_some() || models.catalog.knows(provider, model) {
        return Ok(answer(said));
    }
    let Some(connection) = connection else {
        return Ok(answer(None));
    };
    let stored = Reads::new(call).stored(&connection.secret_id).await?;
    let of = |stored: &Stored| {
        let sees = if kind(stored) == SERVER {
            let server = Server {
                models,
                stored,
                model: connection.default_model.as_deref(),
                sees: connection.sees,
            };
            server.settings(model).get("images").cloned()
        } else {
            Some(field(stored, "models").at(trim(model)).at("images").clone())
        };
        let sees = sees.filter(|sees| !sees.is_nullish());
        sees.map(|sees| sees.is_truthy())
    };
    Ok(answer(stored.and_then(|stored| of(&stored))))
}

/// Whether the main model takes pictures where runs use it.
async fn main_sees(call: &Call, choice: &Choice, own: bool) -> Result<bool, Error> {
    if choice.offering.is_some() {
        return Ok(false);
    }
    let connection = if own {
        let connections = Connections::new(call, &call.db);
        connections.serving(choice).await?
    } else {
        // This server's model runs on its own key.
        None
    };
    // Only what an account lists is not known without asking.
    let entries = if canonical(&choice.provider) == CODEX {
        offered(call, Mode::Shown, Purpose::Main).await?
    } else {
        Vec::new()
    };
    let entry = entries.iter().find(|entry| {
        entry.provider() == canonical(&choice.provider) && entry.id() == choice.model
    });
    let said = entry.and_then(|entry| entry.sees());
    sees(call, choice, connection.as_ref(), said).await
}

/// The models of a purpose as settings show them.
async fn shown(
    call: &Call,
    purpose: Purpose,
    role: Role,
    usual: Option<Choice>,
) -> Result<Value, Error> {
    let choice = role.primary.as_ref().or(usual.as_ref());
    let choice = choice.filter(|_| purpose == Purpose::Main);
    let sees = match choice {
        // Whether it does is only a hint, so not finding out changes nothing.
        Some(choice) => main_sees(call, choice, role.primary.is_some()).await.ok(),
        None => None,
    };
    let one = |choice: &Option<Choice>| {
        let choice = choice.as_ref().map(Choice::shown);
        choice.map_or(Value::Null, Value::from)
    };
    let backups = role.backups.iter().map(|backup| backup.shown().into());
    let mut shown = Object::from_iter([
        ("primary", one(&role.primary)),
        ("backups", Value::Array(backups.collect())),
        ("deploymentPrimary", one(&usual)),
    ]);
    if let Some(sees) = sees {
        shown.insert("seesImages", sees);
    }
    Ok(shown.into())
}

pub async fn view(call: &Call, purpose: Purpose, asked: Option<Holder>) -> Result<Value, Error> {
    let role = role(&call.db, &call.actor, purpose.name(), asked);
    let (role, usual) = tokio::try_join!(role, usual(call, purpose, asked))?;
    shown(call, purpose, role, usual).await
}

/// Saves the models of a purpose, and answers what settings show then.
pub async fn set(
    call: &Call,
    place: Place,
    purpose: Purpose,
    patch: &Patch,
) -> Result<Value, Error> {
    if let Some(Some(primary)) = &patch.primary {
        check(call, purpose, &[&primary.choice], true).await?;
    }
    let backups = patch.backups.iter().flatten();
    let backups: Vec<&Choice> = backups.map(|wanted| &wanted.choice).collect();
    check(call, purpose, &backups, false).await?;
    let usual = usual(call, purpose, place.asked).await?;
    let role = update(call, place, purpose.name(), patch).await?;
    // It may have taken the place of the organization's model here.
    if purpose == Purpose::Main && patch.primary.is_some() {
        signal(call);
    }
    shown(call, purpose, role, usual).await
}

/// Tells the member's clients that their choices changed.
pub fn signal(call: &Call) {
    let topic = format!("preferences:{}", call.actor.user_id);
    let signals = &call.services.signals;
    signals.space_changed(&topic, "preferences");
}

pub(super) fn bad(message: impl Into<String>) -> Error {
    Refused::new("BAD_REQUEST", 400, message).into()
}

/// How much thinking a choice can ask its model for, with what a member's own server says.
#[derive(Default)]
pub(super) struct Thinking {
    /// Nothing where nobody knows.
    pub levels: Option<Vec<String>>,
    /// The secret it was read from, with its text as it was stored then.
    pub secret: Option<(String, String)>,
    /// The models the connection offers, the one it was saved with first.
    pub enabled: Vec<String>,
    /// Those it names itself, where it does.
    pub listed: Option<Vec<String>>,
}

pub(super) async fn thinking(call: &Call, choice: &Choice) -> Result<Thinking, Error> {
    let models = &call.services.site.models;
    let (provider, model) = (choice.provider.as_str(), choice.model.as_str());
    let is_program = program(provider).is_some();
    if provider != COMPATIBLE && !is_program {
        let entry = models.catalog.get(provider, model);
        return Ok(Thinking {
            levels: entry.and_then(|entry| texts(entry.get("thinkingLevels"))),
            ..Thinking::default()
        });
    }
    let off = || Some(vec!["off".to_owned()]);
    let connection = Connections::new(call, &call.db).serving(choice).await?;
    let Some(connection) = connection else {
        return Ok(Thinking {
            levels: if is_program { None } else { off() },
            ..Thinking::default()
        });
    };
    let secret = secret(call, &connection.secret_id).await?;
    let stored = match &secret {
        Some(secret) => secret.stored(call, "selection").await,
        None => None,
    };
    let stored = stored.unwrap_or_default();
    let secret = secret.map(|secret| (secret.id, secret.sealed));
    if is_program {
        let levels = field(&stored, "modelThinkingLevels").at(trim(model));
        let levels = texts(levels).filter(|_| kind(&stored) == CLI);
        return Ok(Thinking {
            levels: levels.and_then(|levels| match levels.is_empty() {
                true => off(),
                false => Some(levels),
            }),
            secret,
            ..Thinking::default()
        });
    }
    let server = Server {
        models,
        stored: &stored,
        model: connection.default_model.as_deref(),
        sees: connection.sees,
    };
    let (all, is_server) = (server.enabled(), kind(&stored) == SERVER);
    let listed = enabled(&stored).filter(|_| is_server);
    let has = is_server && (listed.is_none() || all.iter().any(|id| id == trim(model)));
    let levels = if has {
        let levels = server.levels(trim(model)).into_iter();
        Some(levels.map(str::to_owned).collect())
    } else {
        off()
    };
    Ok(Thinking {
        levels,
        secret,
        enabled: all,
        listed,
    })
}

/// A program on this server that members connect themselves.
pub(super) fn program(provider: &str) -> Option<&'static catalog::Agent> {
    let agents = catalog::agents().iter();
    let mut agents = agents.filter(|agent| agent.connection.is_some());
    agents.find(|agent| agent.id == provider)
}

/// Refuses a provider that whoever runs this server left out.
pub(super) fn check_provider(call: &Call, provider: &str) -> Result<(), Error> {
    if call.services.site.models.allows(provider) {
        return Ok(());
    }
    let refused = ClientError::new(Kind::BadRequest, NOT_ALLOWED);
    Err(refused.with_code("model_provider_not_allowed").into())
}

/// Refuses models that would not run for the member.
pub async fn check(
    call: &Call,
    purpose: Purpose,
    choices: &[&Choice],
    programs: bool,
) -> Result<(), Error> {
    if choices.is_empty() {
        return Ok(());
    }
    let entries = for_purpose(call, Mode::Runs, purpose).await?;
    for choice in choices {
        let provider = choice.provider.as_str();
        check_provider(call, provider)?;
        let program = program(provider);
        if let Some(program) = program {
            check_program(call, purpose, program, programs).await?;
        }
        if choice.offering.is_some() {
            let message = "Selected credit offering is unavailable";
            let refused = ClientError::new(Kind::BadRequest, message);
            let code = "MODEL_CREDIT_OFFERING_UNAVAILABLE";
            return Err(refused.with_code(code).into());
        }
        let entry = entries
            .iter()
            .find(|entry| entry.provider() == canonical(provider) && entry.id() == choice.model);
        let connection = Connections::new(call, &call.db).serving(choice).await?;
        let Some(connection) = connection else {
            return Err(bad(NOT_CONNECTED));
        };
        // That another account of the provider has the model does not make it run on this one.
        let serving = entry.and_then(|entry| texts(entry.get("credentialIds")));
        if let (Some(serving), Some(pinned)) = (serving, &choice.credential)
            && !serving.contains(pinned)
        {
            return Err(bad(NOT_HERE));
        }
        if purpose == Purpose::Computer {
            let said = entry.and_then(|entry| entry.sees());
            if !sees(call, choice, Some(&connection), said).await? {
                return Err(bad("Choose a model that can see images"));
            }
        }
        if let Some(level) = &choice.thinking
            && let Some(levels) = thinking(call, choice).await?.levels
            && !levels.contains(level)
        {
            let levels = levels.join(", ");
            return Err(bad(format!("Thinking level must be one of: {levels}")));
        }
        let known = entry.is_some_and(|entry| !entry.is("placeholder"));
        if known && provider != COMPATIBLE {
            continue;
        }
        let connection = Connections::new(call, &call.db).serving(choice).await?;
        let reads = Reads::new(call);
        let missing = lacks(&reads, connection.as_ref(), choice, true, false).await?;
        if let Some(message) = missing {
            return Err(bad(message));
        }
        if provider != COMPATIBLE && program.is_none() {
            return Err(bad(NOT_HERE));
        }
    }
    Ok(())
}

/// Refuses a program where it may not be used.
async fn check_program(
    call: &Call,
    purpose: Purpose,
    program: &catalog::Agent,
    allowed: bool,
) -> Result<(), Error> {
    if purpose != Purpose::Main {
        return Err(bad(
            "Local CLI connections can only be used as the main model.",
        ));
    }
    if !allowed {
        return Err(bad(
            "Local CLI connections can only be used as the main model, not as a backup model.",
        ));
    }
    check_runs(call, program).await
}

/// Refuses a program where it cannot run, or where it would run for more than its one person.
pub(super) async fn check_runs(call: &Call, program: &catalog::Agent) -> Result<(), Error> {
    if !serves_one(call).await? {
        return Err(bad(
            "Personal CLI access runs only on a server with one account, because its sign-in belongs to one person.",
        ));
    }
    if !is_on_a_computer(call) {
        let label = &program.label;
        return Err(bad(format!(
            "{label} is only available on a personal local install running directly on this computer."
        )));
    }
    Ok(())
}
