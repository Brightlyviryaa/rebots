//! The plugins that people browse: those that were reviewed here, and those of two public lists on
//! GitHub, which are only hints of what to install. Mirrors
//! `packages/adapters/src/integrations/plugin-marketplace.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{StreamExt, stream};
use indexmap::IndexMap;
use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{self, parse_json};
use rakazo_core::locks::hold;
use rakazo_core::logging::inherit;
use rakazo_db::query::Queries;
use serde_json::Value as Json;
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};
use url::Url;

use super::catalog::{Entry, Query, category};
use super::classify::{Parts, classify, connects};
use super::github::{Read, Reader, is_commit};
use super::packs::PACKS;
use super::parse::description;
use super::slug;
use super::source::Source;
use crate::models::outside::Asker;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

struct Registry {
    name: &'static str,
    /// The repository at GitHub.
    path: &'static str,
    list: &'static str,
    /// Where a plugin describes itself.
    manifest: &'static str,
    /// What the registry says is in its plugins, also in those that are kept elsewhere. The other
    /// one has all of its plugins in its own repository, whose files tell.
    index: Option<&'static str>,
}

const REGISTRIES: [Registry; 2] = [
    Registry {
        name: "Cursor",
        path: "/cursor/plugins",
        list: ".cursor-plugin/marketplace.json",
        manifest: ".cursor-plugin/plugin.json",
        index: None,
    },
    Registry {
        name: "xAI",
        path: "/xai-org/plugin-marketplace",
        list: ".grok-plugin/marketplace.json",
        manifest: ".grok-plugin/plugin.json",
        index: Some(".grok-plugin/plugin-index.json"),
    },
];

/// Written for another app's own interface.
const HOST_SPECIFIC: [&str; 2] = ["cursor-sdk", "origin-apps"];
/// Skills shown to people who did not search.
const FEATURED: [&str; 1] = ["teaching"];

const HOUR: Duration = Duration::from_secs(60 * 60);
const FRESH: Duration = Duration::from_secs(10 * 60);
const LIMIT: Duration = Duration::from_secs(15);
const AT_ONCE: usize = 16;
const MOST_PLUGINS: usize = 1_000;
const LIST_BYTES: usize = 2_000_000;
const TREE_BYTES: usize = 8_000_000;
const MANIFEST_BYTES: usize = 64_000;
const SERVERS_BYTES: usize = 256_000;
/// How many addresses that could not be previewed are known at once.
const MOST_HIDDEN: usize = 1_000;
const MISSING: &str = "Request failed: HTTP 404";

/// What a registry lists that can be installed here.
pub struct Listing {
    pub entries: Vec<Entry>,
    pub skipped: usize,
}

type Outcome = Result<Arc<Listing>, Failure>;

/// What was found out about files of a registry's plugins, which holds for an hour.
struct Known<T>(Mutex<HashMap<String, (Instant, T)>>);

impl<T> Default for Known<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Known<T> {
    fn get(&self, address: &str) -> Option<T> {
        let known = hold(&self.0);
        let (until, what) = known.get(address)?;
        (*until > Instant::now()).then(|| what.clone())
    }

    fn keep(&self, address: String, what: T) {
        let now = Instant::now();
        let mut known = hold(&self.0);
        known.retain(|_, (until, _)| *until > now);
        known.insert(address, (now + HOUR, what));
    }

    /// Reads a file and keeps what `find` makes of it. That there is none is kept as well, and no
    /// other failure.
    async fn read(
        &self,
        reader: &impl Read,
        address: String,
        most_bytes: usize,
        until: Instant,
        find: impl Fn(&str) -> T,
    ) -> Option<T>
    where
        T: Default,
    {
        if let Some(known) = self.get(&address) {
            return Some(known);
        }
        let read = timeout_at(until, reader.read(address.clone(), most_bytes));
        let found = match read.await.ok()? {
            Ok(text) => find(&text),
            Err(failure) if failure.message == MISSING => T::default(),
            Err(_) => return None,
        };
        self.keep(address, found.clone());
        Some(found)
    }
}

/// What a plugin's manifest says of how it is shown.
#[derive(Clone, Default)]
struct Manifest {
    display_name: Option<String>,
    category: Option<String>,
    logo: Option<String>,
}

/// The files of a repository with their sizes.
type Tree = Vec<(String, usize)>;

/// What was read of a registry until it is read again, and that reading.
#[derive(Default)]
struct Kept {
    listing: Option<(Instant, Arc<Listing>)>,
    pending: Option<watch::Receiver<Option<Outcome>>>,
}

#[derive(Default)]
pub struct Shelf {
    listing: Mutex<Kept>,
    tree: Mutex<Option<(Instant, Arc<Tree>)>>,
    manifests: Known<Manifest>,
    /// The connectors that a plugin's list of servers gives, if all of them can be used.
    servers: Known<Option<usize>>,
}

/// What was read of the registries. Everyone who browses at once waits for the same answers.
#[derive(Default)]
pub struct Marketplace {
    shelves: [Arc<Shelf>; 2],
    /// Plugins that could not be previewed, or only in part, are not listed for an hour.
    hidden: Mutex<IndexMap<String, Instant>>,
}

/// A text without the space around it, if it has something and is not too long.
fn short(value: Option<&Json>, most: usize) -> Option<String> {
    let text = js::trim(value?.as_str()?);
    (!text.is_empty() && js::length(text) <= most).then(|| text.to_owned())
}

fn display_name(name: &str) -> String {
    let is_between = |one: char| matches!(one, '-' | '_') || js::is_space(one);
    let words = name.split(is_between).filter(|word| !word.is_empty());
    let words = words.map(|word| {
        let mut rest = word.chars();
        match rest.next().filter(|first| first.len_utf16() == 1) {
            Some(first) => first.to_uppercase().chain(rest).collect(),
            None => word.to_owned(),
        }
    });
    words.collect::<Vec<String>>().join(" ")
}

/// Where an entry of a registry's list is, with its pin.
fn place(registry: &Registry, source: &Json) -> Option<(String, Option<String>)> {
    let text = |name: &str| {
        let text = source.get(name)?.as_str()?;
        (js::length(text) <= 2048).then_some(text)
    };
    let here = |folder: &str| format!("https://github.com{}#{folder}", registry.path);
    if let Some(source) = source.as_str() {
        if js::length(source) > 2048 {
            return None;
        }
        let is_whole = source.starts_with("https://");
        let folder = source.strip_prefix("./").unwrap_or(source);
        let address = if is_whole {
            source.into()
        } else {
            here(folder)
        };
        return Some((address, None));
    }
    let at_address = || {
        let is_address = source.get("source")?.as_str() == Some("url");
        let (url, pin) = (text("url")?, text("sha").filter(|pin| is_commit(pin))?);
        let folder = match source.get("path") {
            Some(_) => text("path")?,
            None => "",
        };
        let inside = folder
            .strip_prefix('.')
            .filter(|rest| rest.starts_with('/'));
        let inside = inside.unwrap_or(folder);
        let inside = inside.strip_prefix('/').unwrap_or(inside);
        let address = match folder.is_empty() {
            true => url.to_owned(),
            false => format!("{url}#{inside}"),
        };
        is_address.then(|| (address, Some(pin.to_owned())))
    };
    let beside = || {
        let is_local = source.get("type")?.as_str() == Some("local");
        let folder = text("path").filter(|_| is_local)?.strip_prefix("./")?;
        Some((here(folder), None))
    };
    at_address().or_else(beside)
}

fn texts(value: Option<&Json>, most: usize, longest: usize) -> Option<Vec<String>> {
    let texts = value?.as_array().filter(|texts| texts.len() <= most)?;
    let texts = texts.iter().map(|text| {
        let text = text.as_str()?;
        (js::length(text) <= longest).then(|| text.to_owned())
    });
    texts.collect()
}

fn homepage(value: Option<&Json>) -> Option<String> {
    let text = js::trim(value?.as_str()?);
    Url::parse(text).ok()?;
    let text = text.replace(['\t', '\n', '\r'], "");
    (js::length(&text) <= 2048).then_some(text)
}

/// An entry of a registry's list, or nothing for one that cannot be installed here.
fn entry(registry: &Registry, listed: &Json) -> Option<Entry> {
    let name = short(listed.get("name"), 120)?;
    let words = match listed.get("description") {
        Some(words) => Some(words.as_str().filter(|words| js::length(words) <= 4000)?),
        None => None,
    };
    let keywords = match listed.get("keywords") {
        Some(words) => texts(Some(words), 50, 120)?,
        None => Vec::new(),
    };
    let (address, pin) = place(registry, listed.get("source")?)?;
    if HOST_SPECIFIC.contains(&name.to_lowercase().as_str()) {
        return None;
    }
    let source = Source::parse(&address).ok()?;
    if !source.git.starts_with("https://github.com/") {
        return None;
    }
    let is_other = |own: &String| pin.as_ref().is_some_and(|pin| pin != own);
    if source.reference.as_ref().is_some_and(is_other) {
        return None;
    }
    let pin = pin.or_else(|| source.reference.clone());
    let pinned = source.address(pin.as_deref());
    let category = short(listed.get("category"), 60);
    Some(Entry {
        id: format!("{}:{pinned}", registry.name),
        display_name: display_name(&name),
        description: description(words),
        keywords,
        category: category.map(|category| category.to_lowercase()),
        logo: None,
        homepage: homepage(listed.get("homepage")),
        domains: texts(listed.get("domains"), 20, 253).unwrap_or_default(),
        registry: registry.name.into(),
        source: pinned,
        installed_source: source.address(None),
        has_connector: false,
        skill_count: 0,
        featured: None,
        name,
    })
}

/// The entries of a registry's list, and how many were left out.
fn entries(registry: &Registry, list: &str) -> Result<(Vec<Entry>, usize), Failure> {
    let list: Json = parse_json(list)?;
    let plugins = list.get("plugins").and_then(Json::as_array);
    let plugins = plugins.filter(|plugins| plugins.len() <= MOST_PLUGINS);
    let plugins = plugins.ok_or_else(|| Failure::new("Invalid marketplace index"))?;
    let mut entries = IndexMap::new();
    for one in plugins.iter().filter_map(|listed| entry(registry, listed)) {
        entries.entry(one.source.clone()).or_insert(one);
    }
    let skipped = plugins.len() - entries.len();
    Ok((entries.into_values().collect(), skipped))
}

fn is_logo(path: &str) -> bool {
    let is_plain = |one: u8| one.is_ascii_alphanumeric() || b"_./-".contains(&one);
    let lower = path.to_ascii_lowercase();
    let kinds = [".svg", ".png", ".jpg", ".jpeg", ".webp"];
    let mut before = kinds.iter().filter_map(|kind| lower.strip_suffix(kind));
    path.len() <= 512
        && path.bytes().all(is_plain)
        && !path.starts_with('/')
        && !path.contains("..")
        && before.any(|before| !before.is_empty())
}

impl Manifest {
    fn read(text: &str) -> Self {
        let fields: Json = parse_json(text).unwrap_or_default();
        let logo = fields.get("logo").and_then(Json::as_str);
        Self {
            display_name: short(fields.get("displayName"), 120),
            category: short(fields.get("category"), 60),
            logo: logo.filter(|logo| is_logo(logo)).map(str::to_owned),
        }
    }
}

/// What a registry says is in each of its plugins, with the commit it means.
type Index = HashMap<String, (Option<String>, Option<Parts>)>;

/// Skills and servers that are reached over the web can be installed, and nothing else. What the
/// index cannot tell, a preview does.
fn indexed(components: &serde_json::Map<String, Json>) -> Result<Option<Parts>, Failure> {
    let wrong = || Failure::new("Invalid component index");
    let (mut skills, mut servers, mut is_whole) = (0, 0, true);
    for (kind, parts) in components {
        let parts = parts.as_array().ok_or_else(wrong)?;
        let mut is_web = true;
        for part in parts {
            let part = part.as_object().ok_or_else(wrong)?;
            let words = part.get("description");
            if words.is_some_and(|words| !words.is_string()) {
                return Err(wrong());
            }
            is_web &= words.and_then(Json::as_str) == Some("http");
        }
        match kind.as_str() {
            "skills" | "agents" | "commands" => skills += parts.len(),
            "mcpServers" if is_web => servers += parts.len(),
            _ => is_whole &= parts.is_empty(),
        }
    }
    let parts = Parts::new(servers, skills);
    Ok(parts.filter(|_| is_whole))
}

fn index(text: &str) -> Result<Index, Failure> {
    let wrong = || Failure::new("Invalid component index");
    let index: Json = parse_json(text)?;
    let plugins = index.get("plugins").and_then(Json::as_object);
    let plugins = plugins.ok_or_else(wrong)?.iter().map(|(name, plugin)| {
        let commit = match plugin.get("sha") {
            Some(commit) => Some(commit.as_str().ok_or_else(wrong)?.to_owned()),
            None => None,
        };
        let components = plugin.get("components").and_then(Json::as_object);
        let parts = indexed(components.ok_or_else(wrong)?)?;
        Ok((name.clone(), (commit, parts)))
    });
    plugins.collect()
}

fn tree(text: &str) -> Result<Tree, Failure> {
    let incomplete = || Failure::new("Registry tree is incomplete");
    let tree: Json = parse_json(text)?;
    let is_cut = tree.get("truncated").and_then(Json::as_bool) == Some(true);
    let listed = tree.get("tree").and_then(Json::as_array);
    let listed = listed.filter(|_| !is_cut).ok_or_else(incomplete)?.iter();
    let files = listed.filter(|one| one.get("type").and_then(Json::as_str) == Some("blob"));
    let files = files.map(|one| {
        let path = one
            .get("path")
            .and_then(Json::as_str)
            .ok_or_else(incomplete)?;
        let size = one.get("size").and_then(Json::as_u64).unwrap_or(0);
        Ok((path.to_owned(), usize::try_from(size).unwrap_or(usize::MAX)))
    });
    files.collect()
}

/// The commit in an entry's address.
fn pin(source: &str) -> Option<&str> {
    let mut places = source.match_indices('@');
    places.find_map(|(at, _)| source.get(at + 1..at + 41).filter(|pin| is_commit(pin)))
}

/// Reads one registry.
pub struct Reading<R> {
    registry: &'static Registry,
    shelf: Arc<Shelf>,
    reader: R,
    until: Instant,
}

impl<R: Read> Reading<R> {
    /// Nothing where there is no such registry.
    pub fn of(at: usize, shelf: Arc<Shelf>, reader: R) -> Option<Self> {
        Some(Self {
            registry: REGISTRIES.get(at)?,
            shelf,
            reader,
            until: Instant::now() + LIMIT,
        })
    }

    fn raw(&self) -> String {
        let path = self.registry.path;
        format!("https://raw.githubusercontent.com{path}/HEAD/")
    }

    async fn text(&self, address: String, most_bytes: usize) -> Result<String, Failure> {
        let read = timeout_at(self.until, self.reader.read(address, most_bytes));
        read.await.map_err(super::github::late)?
    }

    /// What is in the registry's repository. GitHub lets nobody ask for this often.
    async fn tree(&self) -> Result<Arc<Tree>, Failure> {
        let kept = hold(&self.shelf.tree).clone();
        if let Some((_, tree)) = kept.filter(|(until, _)| *until > Instant::now()) {
            return Ok(tree);
        }
        let path = self.registry.path;
        let address = format!("https://api.github.com/repos{path}/git/trees/HEAD?recursive=1");
        let read = Arc::new(tree(&self.text(address, TREE_BYTES).await?)?);
        *hold(&self.shelf.tree) = Some((Instant::now() + HOUR, read.clone()));
        Ok(read)
    }

    /// The files of one plugin in the registry's repository tell what it adds.
    async fn parts(&self, contract: &Contract, folder: &str, tree: &Tree) -> Option<Parts> {
        let inside = format!("{folder}/");
        let own = tree.iter().filter_map(|(path, size)| {
            let path = path.strip_prefix(&inside)?;
            Some((path, *size))
        });
        let own: Vec<(&str, usize)> = own.collect();
        let mut list = own.iter().map(|(path, _)| *path);
        let list = list.find(|path| super::paths::SERVERS.contains(path));
        let servers = match list {
            Some(list) => {
                let address = format!("{}{inside}{list}", self.raw());
                let connects = |text: &str| connects(contract, list, text);
                let servers = &self.shelf.servers;
                let read = servers.read(&self.reader, address, SERVERS_BYTES, self.until, connects);
                read.await.flatten()
            }
            None => Some(0),
        };
        classify(&own, servers)
    }

    /// Adds what an entry's own files say, or answers nothing where the plugin could not be
    /// installed as a whole.
    async fn detailed(
        &self,
        contract: &Contract,
        mut entry: Entry,
        index: Option<&Index>,
        tree: &Tree,
    ) -> Option<Entry> {
        let here = format!("https://github.com{}#", self.registry.path);
        let folder = entry.installed_source.strip_prefix(&here);
        let folder = folder
            .filter(|folder| !folder.is_empty())
            .map(str::to_owned);
        let mut manifest = Manifest::default();
        if let Some(folder) = &folder {
            let address = format!("{}{folder}/{}", self.raw(), self.registry.manifest);
            let known = &self.shelf.manifests;
            let read = known.read(
                &self.reader,
                address,
                MANIFEST_BYTES,
                self.until,
                Manifest::read,
            );
            manifest = read.await.unwrap_or_default();
        }
        let parts = match (index, &folder) {
            (Some(index), _) => {
                let (commit, parts) = index.get(&entry.name)?;
                let pin = pin(&entry.source);
                // Another commit may have other parts.
                let is_same = pin.is_none_or(|pin| commit.as_deref() == Some(pin));
                parts.clone().filter(|_| is_same)?
            }
            (None, Some(folder)) => self.parts(contract, folder, tree).await?,
            (None, None) => return None,
        };
        let is_shown = parts.has_connector || FEATURED.contains(&&*entry.name.to_lowercase());
        entry.featured = (!is_shown).then_some(false);
        entry.has_connector = parts.has_connector;
        entry.skill_count = parts.skills;
        entry.display_name = manifest.display_name.unwrap_or(entry.display_name);
        let category = manifest.category.map(|category| category.to_lowercase());
        entry.category = entry.category.or(category);
        entry.logo = folder.zip(manifest.logo).map(|(folder, logo)| {
            let logo = logo.strip_prefix("./").unwrap_or(&logo);
            format!("{}{folder}/{logo}", self.raw())
        });
        Some(entry)
    }

    pub async fn listing(&mut self, contract: &Contract) -> Result<Listing, Failure> {
        let address = format!("{}{}", self.raw(), self.registry.list);
        let list = self.text(address, LIST_BYTES).await?;
        let (listed, skipped) = entries(self.registry, &list)?;
        self.until = Instant::now() + LIMIT;
        let (index, tree) = match self.registry.index {
            Some(path) => {
                let text = self
                    .text(format!("{}{path}", self.raw()), LIST_BYTES)
                    .await?;
                (Some(index(&text)?), Arc::default())
            }
            None => (None, self.tree().await?),
        };
        let count = listed.len();
        let reading = &*self;
        let (index, tree) = (index.as_ref(), &*tree);
        let detailed = listed.into_iter();
        let detailed = detailed.map(|entry| reading.detailed(contract, entry, index, tree));
        let detailed = stream::iter(detailed).buffered(AT_ONCE);
        let detailed = detailed.filter_map(async |entry| entry);
        let entries: Vec<Entry> = detailed.collect().await;
        Ok(Listing {
            skipped: skipped + count - entries.len(),
            entries,
        })
    }
}

impl Marketplace {
    /// What a registry lists. What was read some time ago answers while it is read again.
    async fn listing(&self, services: &Arc<Services>, asker: Option<&Asker>, at: usize) -> Outcome {
        let nothing = || Failure::new("The marketplace could not be read");
        let shelf = self.shelves.get(at).ok_or_else(nothing)?;
        let (old, mut pending) = {
            let mut kept = hold(&shelf.listing);
            let old = kept.listing.clone();
            if let Some((until, listing)) = &old
                && *until > Instant::now()
            {
                return Ok(listing.clone());
            }
            let pending = kept.pending.clone();
            let pending = pending.filter(|pending| pending.has_changed().is_ok());
            let pending = pending.unwrap_or_else(|| {
                let (done, pending) = watch::channel(None);
                let reader = Reader::of(services, asker.cloned());
                let (services, shelf) = (services.clone(), shelf.clone());
                let tasks = services.signals.tasks.clone();
                tasks.spawn(inherit(async move {
                    let read = match Reading::of(at, shelf.clone(), reader) {
                        Some(mut reading) => reading.listing(&services.contract).await,
                        None => Err(nothing()),
                    };
                    let read = read.map(Arc::new);
                    let mut kept = hold(&shelf.listing);
                    if let Ok(listing) = &read {
                        kept.listing = Some((Instant::now() + FRESH, listing.clone()));
                    }
                    kept.pending = None;
                    done.send_replace(Some(read));
                }));
                pending
            });
            kept.pending = Some(pending.clone());
            (old, pending)
        };
        if let Some((_, listing)) = old {
            return Ok(listing);
        }
        let read = pending.wait_for(Option::is_some).await;
        let read = read.map_err(|error| Failure::of(&error))?.clone();
        read.unwrap_or_else(|| Err(nothing()))
    }

    /// Reads the registries, so that whoever browses first does not wait for GitHub.
    pub async fn warm(&self, services: &Arc<Services>) -> Result<(), Failure> {
        let (one, other) = tokio::join!(
            self.listing(services, None, 0),
            self.listing(services, None, 1)
        );
        one.and(other).map(|_| ())
    }

    fn is_hidden(&self, source: &str) -> bool {
        let hidden = hold(&self.hidden);
        hidden
            .get(source)
            .is_some_and(|until| *until > Instant::now())
    }

    /// Lists a plugin again that can be previewed.
    pub fn show(&self, source: &str) {
        hold(&self.hidden).shift_remove(source);
    }

    pub fn hide(&self, source: &str) {
        let now = Instant::now();
        let mut hidden = hold(&self.hidden);
        hidden.shift_remove(source);
        hidden.retain(|_, until| *until > now);
        if hidden.len() >= MOST_HIDDEN {
            hidden.shift_remove_index(0);
        }
        hidden.insert(source.to_owned(), now + HOUR);
    }
}

/// The plugins that were reviewed here, each as it was reviewed last.
async fn reviewed(call: &Call) -> Result<Vec<Entry>, Error> {
    let sql = r#"SELECT "pinnedSource", "name", "description", "category", "logo", "website", "hasConnector", "skillCount"
        FROM "plugin_submissions" WHERE "status" = 'approved' AND "pinnedSource" IS NOT NULL
        ORDER BY "reviewedAt" DESC"#;
    let mut entries: IndexMap<String, Entry> = IndexMap::new();
    for row in call.db.rows(sql, &[]).await? {
        let source: String = row.try_get(0)?;
        let installed_source = Source::parse(&source).map_err(Failure::new)?.address(None);
        if entries.contains_key(&installed_source) {
            continue;
        }
        let display_name: String = row.try_get(1)?;
        let name = slug(&display_name);
        let stored: Option<String> = row.try_get(3)?;
        let entry = Entry {
            id: format!("Rakazo:{source}"),
            category: stored.or_else(|| category(&name, None).map(str::to_owned)),
            name,
            display_name,
            description: row.try_get(2)?,
            keywords: Vec::new(),
            logo: row.try_get(4)?,
            homepage: row.try_get(5)?,
            domains: Vec::new(),
            registry: "Rakazo".into(),
            source,
            installed_source: installed_source.clone(),
            has_connector: row.try_get(6)?,
            skill_count: u32::try_from(row.try_get::<_, i32>(7)?).unwrap_or_default(),
            featured: None,
        };
        entries.insert(installed_source, entry);
    }
    Ok(entries.into_values().collect())
}

/// What someone who looks for this finds. A plugin that more than one list has is shown once, as it
/// was reviewed here.
pub async fn catalog(call: &Call, query: &str) -> Result<Value, Error> {
    let marketplace = &call.services.marketplace;
    let asker = Asker::of(call);
    let (reviewed, one, other) = tokio::join!(
        reviewed(call),
        marketplace.listing(&call.services, Some(&asker), 0),
        marketplace.listing(&call.services, Some(&asker), 1)
    );
    let query = Query::new(query);
    let mut entries = reviewed?;
    let packs = PACKS.iter().map(|pack| &pack.entry);
    let packs = packs.filter(|pack| {
        let is_known = entries
            .iter()
            .any(|entry| entry.installed_source == pack.installed_source);
        !is_known && !marketplace.is_hidden(&pack.source)
    });
    let packs: Vec<Entry> = packs.cloned().collect();
    entries.extend(packs);
    let own: Vec<String> = entries
        .iter()
        .map(|entry| entry.installed_source.clone())
        .collect();
    entries.retain(|entry| query.finds(entry));
    let (mut skipped, mut unavailable) = (0, Vec::new());
    for (registry, listing) in REGISTRIES.iter().zip([one, other]) {
        let Ok(listing) = listing else {
            unavailable.push(registry.name.to_owned());
            continue;
        };
        skipped += listing.skipped;
        let listed = listing.entries.iter();
        let listed = listed.filter(|entry| {
            !own.contains(&entry.installed_source) && !marketplace.is_hidden(&entry.source)
        });
        entries.extend(listed.filter_map(|entry| query.found(entry)));
    }
    entries.sort_by(Entry::compare);
    let entries: Vec<Value> = entries.iter().map(Entry::shown).collect();
    Ok(Object::from_iter([
        ("entries", Value::from(entries)),
        ("unavailableRegistries", unavailable.into()),
        ("skippedEntries", (skipped as f64).into()),
    ])
    .into())
}
