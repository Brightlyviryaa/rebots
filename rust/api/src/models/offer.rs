//! The models a member can pick here: the catalog of this server with what their own accounts and
//! keys have now. Mirrors `chatCatalog` with what it uses in `apps/api/src/routes/context.ts`, and
//! the merging halves of `pi-live-catalog.ts`, `pi-codex-catalog.ts` and
//! `cli-models/personal-cli-connections.ts` in `packages/adapters/src`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use futures_util::future::{join, join_all, try_join_all};
use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::compare_counting;
use rakazo_db::query::Queries;

use super::access::{Access, Mode, is_restricted, runs_with};
use super::catalog::{self, Agent, CODEX, canonical, decision_entries, is_hidden, list_url};
use super::entry::{Catalog, Entry, Said, is_chat, key};
use super::outside::{Asker, OfAccount};
use super::reads::{Reads, of_account, of_key};
use super::secret::{KEY, SIGNED_IN, kind};
use super::{Connection, Connections};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What a model is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Main,
    Approval,
    Computer,
}

impl Purpose {
    pub fn named(name: &str) -> Option<Self> {
        let all = [Self::Main, Self::Approval, Self::Computer];
        all.into_iter().find(|purpose| purpose.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Approval => "approval",
            Self::Computer => "computer",
        }
    }

    fn suits(self, entry: &Entry) -> bool {
        match self {
            Self::Approval => true,
            Self::Main => !entry.decides(),
            Self::Computer => !entry.decides() && entry.sees() != Some(false),
        }
    }
}

/// Lists by the secret of the connection they are of.
type Lists<T> = HashMap<String, Arc<Vec<T>>>;

/// The entries of `all` that `keep` leaves in, changed or not, each provider's followed by the
/// models only its own list has.
fn overlaid(
    all: &[Entry],
    keep: impl Fn(&Entry) -> Option<Entry>,
    mut added: Vec<Entry>,
) -> Vec<Entry> {
    added.sort_by(|one, two| compare_counting(one.id(), two.id()));
    let mut more: HashMap<String, Vec<Entry>> = HashMap::new();
    for entry in added {
        let provider = entry.provider().to_owned();
        more.entry(provider).or_default().push(entry);
    }
    let last: HashMap<&str, usize> = all
        .iter()
        .enumerate()
        .map(|(place, entry)| (entry.provider(), place))
        .collect();
    let mut merged = Vec::with_capacity(all.len());
    for (place, entry) in all.iter().enumerate() {
        merged.extend(keep(entry));
        if last.get(entry.provider()) == Some(&place) {
            merged.extend(more.remove(entry.provider()).into_iter().flatten());
        }
    }
    merged
}

/// The entry with what an account says of the model itself.
fn as_account_says(mut entry: Entry, model: &OfAccount) -> Entry {
    if let Some(images) = model.images {
        entry.set("images", images);
    }
    if let Some(window) = model.window {
        entry.set("contextWindow", window);
    }
    let levels = model.levels();
    if levels.is_empty() {
        let thinks = entry.is("reasoning") || !model.efforts.is_empty();
        entry.set("reasoning", thinks);
    } else {
        entry.set("thinkingLevels", levels);
        entry.set("reasoning", true);
    }
    entry
}

/// A ChatGPT account's own list decides what runs on it, so that it can also bring back a model
/// the catalog leaves out. A list with nothing the catalog knows is of something else.
fn with_accounts(
    catalog: &Catalog,
    available: Vec<Entry>,
    access: &Access,
    lists: &Lists<OfAccount>,
) -> Vec<Entry> {
    let known = |id: &str| catalog.get(CODEX, id).is_some();
    let trusted = lists
        .iter()
        .filter(|(_, models)| models.iter().any(|model| known(&model.id)));
    let trusted: HashMap<&str, HashMap<&str, &OfAccount>> = trusted
        .map(|(secret, models)| {
            let models = models.iter().map(|model| (model.id.as_str(), model));
            (secret.as_str(), models.collect())
        })
        .collect();
    if trusted.is_empty() {
        return available;
    }
    let list_for = |entry: &Entry| {
        let slot = access.slot(CODEX, entry.id())?;
        let plan = entry.provider() == CODEX && slot.kind == Some(SIGNED_IN);
        plan.then(|| trusted.get(slot.secret.as_str())).flatten()
    };
    let available: HashSet<String> = available.iter().map(Entry::key).collect();
    let accounts = access.of(CODEX, SIGNED_IN);
    let ids = accounts.iter().filter_map(|secret| trusted.get(secret));
    let ids: IndexSet<&str> = ids.flat_map(HashMap::keys).copied().collect();
    let added = ids.into_iter().filter(|id| !known(id)).filter_map(|id| {
        let entry = catalog.live(CODEX, id, &Said::default())?;
        let model = list_for(&entry)?.get(id)?;
        Some(as_account_says(entry, model))
    });
    let keep = |entry: &Entry| match list_for(entry) {
        Some(list) => {
            let model = list.get(entry.id())?;
            Some(as_account_says(entry.clone(), model))
        }
        None => available.contains(&entry.key()).then(|| entry.clone()),
    };
    overlaid(catalog.entries(), keep, added.collect())
}

/// What a provider lists for a member's key decides which of its models they are offered. One they
/// picked stays, as its runs say best what is wrong with it.
fn with_keys(
    catalog: &Catalog,
    entries: Vec<Entry>,
    access: &Access,
    lists: &Lists<String>,
    selected: &HashSet<String>,
) -> Vec<Entry> {
    let mut believed: HashMap<&str, HashSet<&str>> = HashMap::new();
    for provider in access.connected() {
        for secret in access.of(provider, KEY) {
            let Some(ids) = lists.get(secret) else {
                continue;
            };
            let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
            if catalog.trusts(provider, &ids) {
                believed.insert(secret, ids);
            }
        }
    }
    let list_for = |provider: &str, id: &str| {
        let slot = access.slot(provider, id)?;
        let keyed = slot.kind == Some(KEY);
        keyed.then(|| believed.get(slot.secret.as_str()))?
    };
    let present: HashSet<String> = entries.iter().map(Entry::key).collect();
    let mut added = Vec::new();
    let providers: IndexSet<&str> = entries.iter().map(Entry::provider).collect();
    for provider in providers {
        if list_url(provider).is_none() {
            continue;
        }
        let secrets = access.of(provider, KEY);
        let ids = secrets.into_iter().filter_map(|secret| lists.get(secret));
        let ids = ids.flat_map(|ids| ids.iter()).map(String::as_str);
        let picked = selected.iter().filter_map(|choice| {
            let id = choice.strip_prefix(provider)?;
            id.strip_prefix(':')
        });
        let ids: HashSet<&str> = ids.chain(picked).collect();
        for id in ids {
            let about = key(provider, id);
            let Some(list) = list_for(provider, id) else {
                continue;
            };
            let wanted = list.contains(id) || selected.contains(&about);
            if wanted && !present.contains(&about) && is_chat(id) {
                added.extend(catalog.live(provider, id, &Said::default()));
            }
        }
    }
    let mut entries = entries;
    entries.retain(|entry| {
        let list = list_for(entry.provider(), entry.id());
        let gone = list.is_some_and(|list| !list.contains(entry.id()));
        !entry.is("catalogProbe") || !gone || selected.contains(&entry.key())
    });
    overlaid(&entries, |entry| Some(entry.clone()), added)
}

/// A model that only its provider lists, as its member's settings for it describe it.
fn as_set(catalog: &Catalog, mut entry: Entry, access: &Access) -> Entry {
    if !entry.is("live") || entry.provider() == CODEX {
        return entry;
    }
    let settings = access.settings(entry.provider(), entry.id());
    let said = |name: &str| {
        let own = settings.at(name);
        let value = if own.is_nullish() {
            entry.get(name)
        } else {
            own
        };
        (!value.is_undefined()).then(|| value.is_truthy())
    };
    let live = |said: &Said| catalog.live(entry.provider(), entry.id(), said);
    let Some(described) = live(&Said {
        images: said("images"),
        reasoning: said("reasoning"),
    }) else {
        return entry;
    };
    let mut usual = Object::new();
    for name in ["images", "reasoning"] {
        let value = entry.get(name);
        if !value.is_undefined() {
            usual.insert(name, value.clone());
        }
    }
    let thinking = live(&Said {
        images: None,
        reasoning: Some(true),
    });
    if let Some(thinking) = thinking {
        usual.insert("thinkingLevels", thinking.get("thinkingLevels").clone());
    }
    entry.set("defaultCapabilities", usual);
    for name in ["reasoning", "thinkingLevels", "images"] {
        entry.set(name, described.get(name).clone());
    }
    entry
}

/// Whether everyone here is one person. A program signs in as somebody, who alone may use it.
pub async fn serves_one(call: &Call) -> Result<bool, Error> {
    let reason = "check that Personal CLI access serves one person";
    // People who only write to bots from a messaging app have no account to sign in to.
    let sql = r#"SELECT count(*) < 2 FROM "user" WHERE "deactivatedAt" IS NULL
        AND "email" NOT LIKE '%@messaging.invalid' AND EXISTS (SELECT 1 FROM "space_members"
            JOIN "member" ON "member"."organizationId" = "space_members"."organizationId"
                AND "member"."userId" = "space_members"."userId"
            WHERE "space_members"."userId" = "user"."id")"#;
    let row = call.services.db.system(reason).first(sql, &[]).await?;
    row.map_or(Ok(true), |row| Ok(row.try_get(0)?))
}

/// Whether this server runs on somebody's computer itself instead of in a container.
pub fn is_on_a_computer(call: &Call) -> bool {
    !Path::new("/.dockerenv").exists()
        && !Path::new("/run/.containerenv").exists()
        && !call.services.site.models.in_docker
}

/// The programs on this server that the member can sign in to.
async fn programs(call: &Call) -> Result<Vec<Entry>, Error> {
    if !serves_one(call).await? || !is_on_a_computer(call) {
        return Ok(Vec::new());
    }
    let models = &call.services.site.models;
    let agents = catalog::agents().iter();
    let agents = agents.filter(|agent| models.allows(&agent.id));
    Ok(agents.filter_map(agent_entry).collect())
}

fn agent_entry(agent: &Agent) -> Option<Entry> {
    let shown = agent.connection.as_ref()?;
    let command = shown.sign_in_command.as_str();
    let setup = Object::from_iter([("signInCommand", command)]);
    let (id, name) = (agent.id.as_str(), shown.display_name.as_str());
    Some(Entry::new(Object::from_iter([
        ("provider", Value::from(id)),
        ("providerName", name.into()),
        ("id", id.into()),
        ("label", name.into()),
        ("billing", shown.billing.as_str().into()),
        ("auth", "cli".into()),
        ("authHint", shown.hint.as_str().into()),
        ("subscription", true.into()),
        ("placeholder", true.into()),
        ("images", agent.images.into()),
        ("cliSetup", setup.into()),
    ])))
}

fn scripted_entry() -> Entry {
    let billing = "No model charges. Deterministic fixture for tests.";
    Entry::new(Object::from_iter([
        ("provider", Value::from("scripted")),
        ("providerName", "Scripted".into()),
        ("id", "scripted".into()),
        ("label", "Scripted runtime (local verification)".into()),
        ("billing", billing.into()),
        ("auth", "api-key".into()),
        ("subscription", false.into()),
    ]))
}

/// What the member's ChatGPT accounts can call now.
async fn of_accounts(asker: &Asker, call: &Call, access: &Access) -> Lists<OfAccount> {
    let mut accounts = Vec::new();
    for id in access.of(CODEX, SIGNED_IN) {
        if let Some(secret) = access.secrets.get(id) {
            let stored = secret.stored(call, "catalog").await;
            accounts.extend(stored.map(|stored| (id, stored)));
        }
    }
    let lists = accounts.iter().map(|(id, stored)| async move {
        let list = of_account(asker, id, stored, true).await?;
        Some(((*id).to_owned(), list))
    });
    join_all(lists).await.into_iter().flatten().collect()
}

/// What providers list for the member's keys now.
async fn of_keys(asker: &Asker, access: &Access) -> Lists<String> {
    let providers = access.connected().into_iter();
    let providers = providers.filter(|provider| list_url(provider).is_some());
    let secrets = providers.flat_map(|provider| {
        let secrets = access.of(provider, KEY).into_iter();
        secrets.filter_map(move |id| Some((provider, access.secrets.get(id)?)))
    });
    let lists = secrets.map(|(provider, secret)| async move {
        let list = of_key(asker, provider, secret).await?;
        Some((secret.id.clone(), list))
    });
    join_all(lists).await.into_iter().flatten().collect()
}

/// Every model the member can pick here for the purpose.
pub async fn offered(call: &Call, mode: Mode, purpose: Purpose) -> Result<Vec<Entry>, Error> {
    let models = &call.services.site.models;
    let catalog = &*models.catalog;
    let access = Access::read(call, mode).await?;
    let runs = |entry: &&Entry| {
        let (provider, id) = (entry.provider(), entry.id());
        let kind = access.slot(provider, id).and_then(|slot| slot.kind);
        runs_with(provider, id, kind, entry.get("auth").as_str())
    };
    let entries: Vec<Entry> = catalog.entries().iter().filter(runs).cloned().collect();
    let asker = Asker::of(call);
    let (accounts, keys) = join(of_accounts(&asker, call, &access), of_keys(&asker, &access)).await;
    let entries = with_accounts(catalog, entries, &access, &accounts);
    let reads = Reads::new(call);
    let none = HashSet::new();
    let mut selected = if keys.is_empty() {
        None
    } else {
        Some(reads.selections().await?)
    };
    let picked = selected.unwrap_or(&none);
    let entries = with_keys(catalog, entries, &access, &keys, picked).into_iter();
    let entries = entries.map(|entry| as_set(catalog, entry, &access));
    let mut entries: Vec<Entry> = entries.collect();
    match purpose {
        Purpose::Main => entries.extend(programs(call).await?),
        Purpose::Approval => {
            entries.extend(decision_entries().filter(|entry| models.allows(entry.provider())));
        }
        Purpose::Computer => {}
    }
    let hidden = |entry: &Entry| is_hidden(entry.provider(), entry.id());
    let needs = |entry: &Entry| access.connects(entry.provider()) && hidden(entry);
    if selected.is_none() && entries.iter().any(needs) {
        selected = Some(reads.selections().await?);
    }
    let picked = selected.unwrap_or(&none);
    entries.retain(|entry| !hidden(entry) || picked.contains(&entry.key()));
    if call.services.site.scripted {
        entries.push(scripted_entry());
    }
    Ok(entries)
}

/// Whether the connection can run the model, which two accounts with one provider can differ in.
async fn serves(
    reads: &Reads<'_>,
    mode: Mode,
    connection: &Connection,
    entry: &Entry,
) -> Result<bool, Error> {
    let catalog = &reads.call.services.site.models.catalog;
    let (provider, id) = (entry.provider(), entry.id());
    let has = catalog.has(provider, id);
    if has && !is_restricted(provider, id) {
        return Ok(true);
    }
    // What no list has, such as models that only decide, is not tied to an account.
    if !has && catalog.live(provider, id, &Said::default()).is_none() {
        return Ok(true);
    }
    let secret = &connection.secret_id;
    if mode == Mode::Shown && provider == CODEX {
        let Some(shown) = reads.shown(secret).await? else {
            return Ok(has);
        };
        if has && runs_with(provider, id, Some(kind(&shown)), None) {
            return Ok(true);
        }
        return Ok(reads.account_lists(secret, &shown, id).await);
    }
    if has {
        // One that cannot be read fails when it runs, not because of its plan.
        return Ok(reads.may_call(secret, provider, id).await? != Some(false));
    }
    reads.lists(secret, provider, id, true).await
}

/// The models with the connections that can run each, where not all of the member's to its provider
/// can.
pub async fn with_connections(
    call: &Call,
    mode: Mode,
    entries: Vec<Entry>,
) -> Result<Vec<Entry>, Error> {
    let connections = Connections::new(call, &call.db).all().await?;
    let mut by_provider: HashMap<&str, Vec<&Connection>> = HashMap::new();
    for listed in &connections {
        let provider = canonical(&listed.connection.provider);
        let of = by_provider.entry(provider).or_default();
        of.push(&listed.connection);
    }
    let reads = &Reads::new(call);
    let by_provider = &by_provider;
    let entries = entries.into_iter().map(|mut entry| async move {
        let owners = by_provider.get(canonical(entry.provider()));
        let owners = owners.filter(|owners| owners.len() > 1);
        let Some(owners) = owners.filter(|_| !entry.is("placeholder") && !entry.decides()) else {
            return Ok(entry);
        };
        let can = owners
            .iter()
            .map(|owner| serves(reads, mode, owner, &entry));
        let can = try_join_all(can).await?;
        let serving = owners.iter().zip(can).filter(|(_, can)| *can);
        let serving: Vec<&str> = serving.map(|(owner, _)| owner.id.as_str()).collect();
        if serving.len() != owners.len() {
            entry.set("credentialIds", serving);
        }
        Ok::<_, Error>(entry)
    });
    try_join_all(entries).await
}

/// The models the member can pick for the purpose, with the connections that can run each.
pub async fn for_purpose(call: &Call, mode: Mode, purpose: Purpose) -> Result<Vec<Entry>, Error> {
    let mut entries = offered(call, mode, purpose).await?;
    entries.retain(|entry| purpose.suits(entry));
    with_connections(call, mode, entries).await
}
