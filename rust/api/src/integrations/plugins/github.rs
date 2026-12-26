//! Reads the files of a plugin from a public repository on GitHub, within limits. Nothing of it is
//! run or written to a disk. Mirrors `fetchGitHubRepo` in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY};
use futures_util::{StreamExt, stream};
use percent_encoding::utf8_percent_encode;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{LATE, REFUSED};
use rakazo_core::js::{COMPONENT, parse_json};
use rakazo_core::skills::SkillFile;
use rakazo_core::web::{self, Reading};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::{Instant, timeout_at};
use url::{Url, form_urlencoded};

use super::paths::{
    self, folder, is_companion, is_component, is_manifest, is_owned, is_plugin_skill, is_resource,
    is_skill, is_within, most_bytes,
};
use super::resources::referenced;
use super::source::{Source, check_path};
use crate::auth::audit;
use crate::models::outside::Asker;
use crate::rpc::Services;

/// One of these in place of a file says why there is no text of it.
pub const TOO_LARGE: &str = "\0";
/// A link is never followed.
pub const LINK: &str = "\u{1}";
/// Only listed, as it was not needed or would not fit.
pub const NOT_READ: &str = "\u{2}";
/// Checked by what the repository says of it, and read when the plugin is installed.
pub const TO_READ: &str = "\u{3}";

pub const MOST_LISTED: usize = 5000;
pub const MOST_SKILLS: usize = 500;
pub const MOST_FILES: usize = 350;
const MOST_CATALOG_FILES: usize = 4000;
pub const MOST_BYTES: usize = 8_000_000;
pub const MOST_CATALOG_BYTES: usize = 30_000_000;
/// Of what is beside one skill.
pub const MOST_RESOURCES: usize = 300;
pub const MOST_RESOURCES_BYTES: usize = 8_000_000;

const READ_LIMIT: Duration = Duration::from_secs(15);
const LIMIT: Duration = Duration::from_secs(30);
const CATALOG_LIMIT: Duration = Duration::from_secs(60);
const COMMIT_BYTES: usize = 512_000;

pub const NOT_JSON: &str = "SyntaxError";
pub const TOO_MANY_FILES: &str = "Plugin directory has too many files";
pub const TOO_MUCH: &str = "Plugin content is too large";
pub const WRONG_PIN: &str = "Plugin commit SHA did not match the requested pin";

/// The memory all plugins read at the same time may take, in units of 1 KiB.
static ROOM: Semaphore = Semaphore::const_new(256 << 10);

/// Reads a public address as text.
pub trait Read: Sync {
    fn read(
        &self,
        address: String,
        most_bytes: usize,
    ) -> impl Future<Output = Result<String, Failure>> + Send;
}

/// Reads what is public. GitHub's lists are asked for with the token of this deployment.
pub struct Reader {
    services: Arc<Services>,
    /// Who is recorded where an address leads into a private network.
    asker: Option<Asker>,
}

impl Reader {
    pub fn of(services: &Arc<Services>, asker: Option<Asker>) -> Self {
        Self {
            services: services.clone(),
            asker,
        }
    }
}

impl Read for Reader {
    async fn read(&self, address: String, most_bytes: usize) -> Result<String, Failure> {
        let outside = &self.services.outside;
        let is_list = address.starts_with("https://api.github.com/");
        let reading = Reading {
            accept: None,
            authorization: outside.github.as_ref().filter(|_| is_list),
            limit: READ_LIMIT,
            most_bytes,
            cut: false,
            hops: 5,
            ports: None,
        };
        let page = web::read(&outside.pages, &address, &reading).await;
        if let (Err(failure), Some(asker)) = (&page, &self.asker)
            && failure.is(REFUSED)
        {
            audit::egress_refused(&self.services, &asker.actor, &asker.caller, failure).await;
        }
        let body = page?.body;
        let text = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body);
        Ok(String::from_utf8_lossy(text).into_owned())
    }
}

#[derive(Clone)]
pub struct File {
    pub path: String,
    pub content: Arc<str>,
    /// What the repository calls this content.
    pub blob: Option<String>,
}

pub struct Repository {
    /// By where they are inside the plugin's folder.
    pub files: Vec<File>,
    pub commit: String,
    /// Of what is in memory.
    pub room: SemaphorePermit<'static>,
}

pub fn is_commit(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|one| matches!(one, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn not_json(error: &serde_json::Error) -> Failure {
    Failure::named(NOT_JSON, error.to_string())
}

/// Work that takes a while without waiting for anything.
pub async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let done = tokio::task::spawn_blocking(work);
    done.await.map_err(|error| Failure::of(&error))?
}

#[derive(Deserialize)]
struct Tree {
    #[serde(default)]
    truncated: bool,
    tree: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    mode: String,
    size: Option<usize>,
    sha: Option<String>,
}

struct Entry {
    path: String,
    size: Option<usize>,
    sha: Option<String>,
}

impl Entry {
    fn size(&self) -> usize {
        self.size.unwrap_or(0)
    }

    fn fits(&self) -> bool {
        self.size() <= most_bytes(&self.path)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// It has a manifest.
    Plugin,
    /// The folder is one skill.
    Skill,
    /// Skills in folders, which are read as far as there is room.
    Catalog,
    Neither,
}

/// What is known of the files, and what is still to be read.
struct Plan {
    kind: Kind,
    entries: Vec<Entry>,
    skills: Vec<String>,
    contents: HashMap<String, File>,
    wanted: Vec<String>,
    /// How many files were or will be read.
    read: usize,
    bytes: usize,
}

impl Plan {
    fn new(tree: &str, prefix: &str) -> Result<Self, Failure> {
        let incomplete = || Failure::new("Plugin repository tree is incomplete");
        let tree: Tree = parse_json(tree).map_err(|error| match error.is_data() {
            true => incomplete(),
            false => not_json(&error),
        })?;
        if tree.truncated {
            return Err(incomplete());
        }
        let mut listed = tree.tree;
        listed.retain_mut(|one| match one.path.strip_prefix(prefix) {
            Some(path) => {
                one.path = path.to_owned();
                true
            }
            None => false,
        });
        for one in &listed {
            check_path(&one.path).map_err(Failure::new)?;
        }
        let is_link = |one: &Listed| one.mode == "120000";
        let entries = listed
            .iter()
            .filter(|one| one.kind == "blob" && !is_link(one));
        let entries = entries.map(|one| Entry {
            path: one.path.clone(),
            size: one.size,
            sha: one.sha.clone().filter(|sha| !sha.is_empty()),
        });
        let mut entries: Vec<_> = entries.collect();
        entries.sort_by(|one, other| {
            let (one, other) = (one.path.encode_utf16(), other.path.encode_utf16());
            one.cmp(other)
        });
        if entries.len() > MOST_LISTED {
            return Err(Failure::new(TOO_MANY_FILES));
        }
        let paths = || entries.iter().map(|entry| entry.path.as_str());
        let kind = if paths().any(is_manifest) {
            Kind::Plugin
        } else if paths().any(|path| path == paths::SKILL) {
            Kind::Skill
        } else if paths().any(is_skill) {
            Kind::Catalog
        } else {
            Kind::Neither
        };
        let is_wanted: fn(&str) -> bool = match kind {
            Kind::Plugin => is_plugin_skill,
            Kind::Skill => |path| path == paths::SKILL,
            _ => is_skill,
        };
        let skills = paths().filter(|path| is_wanted(path));
        let skills: Vec<String> = skills.map(str::to_owned).collect();
        if kind == Kind::Catalog && skills.len() > MOST_SKILLS {
            return Err(Failure::new("Skill catalog has too many skills"));
        }
        let others = paths().filter(|path| kind == Kind::Skill && !is_wanted(path));
        let others = others.filter(|path| is_skill(path)).map(folder);
        let others: Vec<String> = others.map(str::to_owned).collect();
        // One skill does not have what belongs to further ones inside its folder.
        let is_apart = |path: &str| others.iter().any(|other| path.starts_with(other));

        let mut contents = HashMap::new();
        for one in &listed {
            let content = if is_apart(&one.path) {
                continue;
            } else if is_link(one) || one.kind == "commit" {
                LINK
            } else if one.kind != "blob" {
                continue;
            } else if skills
                .iter()
                .any(|skill| is_within(&one.path, folder(skill)))
            {
                NOT_READ
            } else {
                ""
            };
            let file = File {
                path: one.path.clone(),
                content: content.into(),
                blob: None,
            };
            contents.insert(one.path.clone(), file);
        }
        let mut plan = Self {
            kind,
            entries,
            skills,
            contents,
            wanted: Vec::new(),
            read: 0,
            bytes: 0,
        };
        plan.choose()?;
        Ok(plan)
    }

    fn mark(&mut self, path: &str, content: &str) {
        if let Some(file) = self.contents.get_mut(path) {
            file.content = content.into();
        }
    }

    fn most_files(&self) -> usize {
        match self.kind {
            Kind::Catalog => MOST_CATALOG_FILES,
            _ => MOST_FILES,
        }
    }

    fn most_bytes(&self) -> usize {
        match self.kind {
            Kind::Catalog => MOST_CATALOG_BYTES,
            _ => MOST_BYTES,
        }
    }

    /// Picks what has to be read in any case.
    fn choose(&mut self) -> Result<(), Failure> {
        let is_plugin = self.kind == Kind::Plugin;
        let is_needed = |entry: &&Entry| match self.kind {
            Kind::Plugin => is_component(&entry.path),
            _ => self.skills.contains(&entry.path),
        };
        let needed = self.entries.iter().filter(is_needed);
        let needed = needed.map(|entry| (entry.path.clone(), entry.fits()));
        for (path, fits) in needed.collect::<Vec<_>>() {
            if !fits {
                match is_plugin {
                    false => self.mark(&path, NOT_READ),
                    true if is_companion(&path) => self.mark(&path, TOO_LARGE),
                    true => return Err(Failure::new("Plugin file is too large")),
                }
            } else if self.read < self.most_files() {
                self.read += 1;
                self.wanted.push(path);
            } else if self.kind == Kind::Catalog {
                self.mark(&path, NOT_READ);
            } else {
                return Err(Failure::new(TOO_MANY_FILES));
            }
        }
        Ok(())
    }

    /// The most its files can take, as the repository tells their sizes.
    fn room(&self) -> usize {
        let sizes = self.entries.iter().filter(|entry| entry.fits());
        let sizes = sizes.map(Entry::size).sum::<usize>();
        sizes.min(self.most_bytes())
    }

    /// Picks the files that the skills read so far refer to.
    fn choose_resources(&mut self, is_preview: bool) {
        let entries: HashMap<&str, &Entry> = self
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry))
            .collect();
        let skills: HashSet<&str> = self.skills.iter().map(String::as_str).collect();
        let mut marked: Vec<(String, Option<String>, bool)> = Vec::new();
        let mut bytes = self.bytes;
        for path in &self.skills {
            let text = self.contents.get(path).map(|file| &*file.content);
            let Ok(skill) = SkillFile::read(text.unwrap_or_default()) else {
                continue;
            };
            let folder = folder(path);
            let owned = self.entries.iter().map(|entry| entry.path.as_str());
            let owned = owned.filter(|file| is_owned(file, path, &skills));
            let owned: Vec<&str> = owned.filter_map(|file| file.strip_prefix(folder)).collect();
            let needed = referenced(&skill.body, &owned).into_iter().filter(|file| {
                let content = self.contents.get(&format!("{folder}{file}"));
                content.is_some_and(|file| &*file.content == NOT_READ) && is_resource(file)
            });
            let needed = needed.filter_map(|file| entries.get(format!("{folder}{file}").as_str()));
            let needed: Vec<&&Entry> = needed.collect();
            let fitting = needed.iter().filter(|entry| entry.fits());
            let fitting: Vec<_> = fitting.collect();
            let size: usize = fitting.iter().map(|entry| entry.size()).sum();
            if needed.len() > MOST_RESOURCES
                || size > MOST_RESOURCES_BYTES
                || self.read + fitting.len() > self.most_files()
                || bytes + size > self.most_bytes()
            {
                continue;
            }
            self.read += fitting.len();
            bytes += size;
            for entry in fitting {
                let is_known = entry.sha.is_some() && entry.size.is_some();
                let later = is_preview && is_known;
                marked.push((entry.path.clone(), entry.sha.clone(), later));
            }
        }
        for (path, blob, later) in marked {
            if let Some(file) = self.contents.get_mut(&path) {
                file.blob = blob;
                if later {
                    file.content = TO_READ.into();
                    continue;
                }
            }
            self.wanted.push(path);
        }
    }

    fn keep(&mut self, path: &str, content: String) -> Result<(), Failure> {
        let file = self.contents.get_mut(path);
        let blob = file.as_ref().and_then(|file| file.blob.as_ref());
        if blob.is_some_and(|blob| is_commit(blob) && *blob != blob_of(&content)) {
            let why = "Plugin companion file did not match the repository tree";
            return Err(Failure::new(why));
        }
        self.bytes += content.len();
        if let Some(file) = file {
            file.content = content.into();
        }
        if self.bytes > self.most_bytes() {
            return Err(Failure::new(TOO_MUCH));
        }
        Ok(())
    }

    fn files(self) -> Vec<File> {
        let mut files: Vec<File> = self.contents.into_values().collect();
        files.sort_by(|one, other| one.path.encode_utf16().cmp(other.path.encode_utf16()));
        files
    }
}

/// The hash git names things by, of these texts after each other.
pub fn sha1(texts: &[&str]) -> String {
    let mut hash = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    texts.iter().for_each(|text| hash.update(text.as_bytes()));
    hex::encode(hash.finish())
}

/// What git calls a file with this content.
fn blob_of(content: &str) -> String {
    sha1(&[&format!("blob {}\0", content.len()), content])
}

pub fn late(_: tokio::time::error::Elapsed) -> Failure {
    Failure::named(LATE, "The operation was aborted due to timeout")
}

/// Where the files of one commit are.
struct Raw<'a> {
    repository: &'a str,
    commit: &'a str,
    prefix: &'a str,
}

impl Raw<'_> {
    fn address(&self, path: &str) -> String {
        let path = format!("{}{path}", self.prefix);
        let parts = path
            .split('/')
            .map(|part| utf8_percent_encode(part, COMPONENT));
        let parts: Vec<String> = parts.map(|part| part.to_string()).collect();
        let Self {
            repository, commit, ..
        } = self;
        let path = parts.join("/");
        format!("https://raw.githubusercontent.com{repository}/{commit}/{path}")
    }

    /// Reads what the plan wants, many at once.
    async fn download(&self, read: &impl Read, plan: &mut Plan) -> Result<(), Failure> {
        let wanted = std::mem::take(&mut plan.wanted);
        let reads = stream::iter(wanted.into_iter().map(|path| async move {
            let content = read.read(self.address(&path), most_bytes(&path)).await?;
            Ok::<_, Failure>((path, content))
        }));
        let mut reads = reads.buffer_unordered(match plan.kind {
            Kind::Catalog => 16,
            _ => 20,
        });
        while let Some(done) = reads.next().await {
            let (path, content) = done?;
            plan.keep(&path, content)?;
        }
        Ok(())
    }
}

/// Reads the plugin at `source`. For a preview, the files beside a skill are checked by what the
/// repository says of them, and not read.
pub async fn fetch(
    read: &impl Read,
    source: &Source,
    is_preview: bool,
) -> Result<Repository, Failure> {
    let url = Url::parse(&source.git).map_err(|error| Failure::of(&error))?;
    if url.host_str() != Some("github.com") {
        let why = "Only public github.com plugin sources are supported right now";
        return Err(Failure::new(why));
    }
    let until = Instant::now() + LIMIT;
    let repository = url.path();
    let query = {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair("per_page", "1");
        if let Some(reference) = &source.reference {
            query.append_pair("sha", reference);
        }
        query.finish()
    };
    // The list leaves out what a commit changed, which asking for one commit would tell too.
    let address = format!("https://api.github.com/repos{repository}/commits?{query}");
    let commits = timeout_at(until, read.read(address, COMMIT_BYTES)).await;
    let commits: Value = parse_json(&commits.map_err(late)??).map_err(|error| not_json(&error))?;
    let known = |at: &str| {
        let known = commits.pointer(at).and_then(Value::as_str);
        known.filter(|known| is_commit(known))
    };
    let commit = known("/0/sha");
    let commit = commit.ok_or_else(|| Failure::new("Could not resolve plugin commit SHA"))?;
    check_pin(source, commit)?;
    let tree = known("/0/commit/tree/sha");
    let tree = tree.ok_or_else(|| Failure::new("Could not resolve plugin tree"))?;
    let address = format!("https://api.github.com/repos{repository}/git/trees/{tree}?recursive=1");
    let tree = timeout_at(until, read.read(address, MOST_BYTES)).await;
    let tree = tree.map_err(late)??;
    let folder = source.folder.as_ref().map(|folder| format!("{folder}/"));
    let prefix = folder.unwrap_or_default();
    let inside = prefix.clone();
    let mut plan = aside(move || Plan::new(&tree, &inside)).await?;
    // A catalog has its own time for what is in it.
    let until = match plan.kind {
        Kind::Catalog => Instant::now() + CATALOG_LIMIT,
        _ => until,
    };
    let units = u32::try_from(plan.room() >> 10).unwrap_or(u32::MAX);
    let room = timeout_at(until, ROOM.acquire_many(units)).await;
    let room = room.map_err(late)?.map_err(|error| Failure::of(&error))?;
    let raw = Raw {
        repository,
        commit,
        prefix: &prefix,
    };
    let reads = raw.download(read, &mut plan);
    timeout_at(until, reads).await.map_err(late)??;
    let mut plan = aside(move || {
        plan.choose_resources(is_preview);
        Ok(plan)
    })
    .await?;
    let reads = raw.download(read, &mut plan);
    timeout_at(until, reads).await.map_err(late)??;
    Ok(Repository {
        files: plan.files(),
        commit: commit.to_owned(),
        room,
    })
}

/// Refuses another commit than the one that was asked for by its whole name.
pub fn check_pin(source: &Source, commit: &str) -> Result<(), Failure> {
    let pin = source.reference.as_deref().filter(|pin| is_commit(pin));
    match pin.is_some_and(|pin| pin != commit) {
        true => Err(Failure::new(WRONG_PIN)),
        false => Ok(()),
    }
}
