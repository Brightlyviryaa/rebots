//! Reads what a plugin's files say. Mirrors `parsePluginDirectory` in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

use std::io::{self, Write};

use indexmap::IndexMap;
use rakazo_contract::Contract;
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::patterns::Pattern;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::github::{
    File, LINK, MOST_BYTES, MOST_CATALOG_BYTES, MOST_LISTED, NOT_READ, TO_READ, TOO_LARGE,
    TOO_MANY_FILES, TOO_MUCH, is_commit, not_json,
};
use super::paths::{MANIFESTS, editor_only, is_hidden_manifest, is_part, is_skill, most_bytes};
use super::servers::{self, Server};
use super::skills::{self, Skill};
use super::source::check_path;

/// The files by where they are, in the order of their paths.
pub type Files = IndexMap<String, File>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    /// Skills without a manifest.
    Skills,
    AgentPlugins,
    Cursor,
    Grok,
    Claude,
    Codex,
}

/// A part of the plugin that is left out.
#[derive(Debug)]
pub struct Skipped {
    pub kind: &'static str,
    pub name: String,
    pub reason: String,
}

#[derive(Debug)]
pub struct Plugin {
    pub format: Format,
    pub name: String,
    pub version: Option<String>,
    pub description: String,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub license: Option<String>,
    pub keywords: Vec<String>,
    pub commit: String,
    pub digest: String,
    /// What installs were known by before files beside skills counted by their git names.
    pub old_digest: Option<String>,
    pub skills: Vec<Skill>,
    pub servers: Vec<Server>,
    pub skipped: Vec<Skipped>,
    /// Skills left out because one that comes with the server has the same name.
    pub builtins: Vec<String>,
}

impl Plugin {
    /// Whether something it would run is missing here. What only an editor runs is not.
    pub fn is_partial(&self) -> bool {
        let is_minor = |part: &Skipped| matches!(part.kind, "unsupported_field" | "editor_only");
        self.skipped.iter().any(|part| !is_minor(part))
    }
}

const SCHEMAS: [&str; 2] = [
    "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
    "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
];
const FIELDS: [&str; 8] = [
    "name",
    "version",
    "description",
    "author",
    "homepage",
    "repository",
    "license",
    "keywords",
];

/// The host apps' own name for a bot in descriptions they publish.
static HOST_BOT: Pattern = Pattern::new(r"(?<!\/)\bGrok\s+Bot\b", "gi");

pub fn description(text: Option<&str>) -> String {
    HOST_BOT.replaced(text.unwrap_or_default(), None, "your bot")
}

/// What is known about the plugin itself.
#[derive(Default)]
struct Manifest {
    name: String,
    version: Option<String>,
    description: Option<String>,
    author: Option<String>,
    homepage: Option<String>,
    repository: Option<String>,
    license: Option<String>,
    keywords: Vec<String>,
}

fn is_name(name: &str) -> bool {
    let is_plain = |one: u8| matches!(one, b'a'..=b'z' | b'0'..=b'9');
    let bytes = name.as_bytes();
    let ends = bytes.first().into_iter().chain(bytes.last());
    name.len() <= 64
        && !name.is_empty()
        && ends.copied().all(is_plain)
        && bytes
            .iter()
            .all(|one| is_plain(*one) || matches!(one, b'.' | b'-'))
        && !name.contains("--")
        && !name.contains("..")
}

/// A field that may be missing, but not hold anything else than a text.
fn optional(fields: &Map<String, Value>, name: &str) -> Option<Option<String>> {
    match fields.get(name) {
        None => Some(None),
        Some(Value::String(text)) => Some(Some(text.clone())),
        Some(_) => None,
    }
}

impl Manifest {
    fn read(fields: &Map<String, Value>) -> Option<Self> {
        let text = |name| optional(fields, name);
        let author = match fields.get("author") {
            None => None,
            Some(Value::Object(author)) => {
                let known = ["name", "email", "url"];
                if author.keys().any(|key| !known.contains(&key.as_str())) {
                    return None;
                }
                optional(author, "email")?;
                optional(author, "url")?;
                optional(author, "name")?
            }
            Some(_) => return None,
        };
        let keywords = match fields.get("keywords") {
            None => Vec::new(),
            Some(Value::Array(words)) => {
                let words = words.iter().map(|word| word.as_str().map(str::to_owned));
                words.collect::<Option<_>>()?
            }
            Some(_) => return None,
        };
        Some(Self {
            name: text("name")?.filter(|name| is_name(name))?,
            version: text("version")?,
            description: text("description")?,
            author,
            homepage: text("homepage")?,
            repository: text("repository")?,
            license: text("license")?,
            keywords,
        })
    }

    /// The manifest a bundle of skills does not have, with a name made of what is around it.
    fn of_skills(files: &Files, fallback: Option<&str>) -> Result<Self, Failure> {
        let mut skills = files.keys().filter(|path| is_skill(path));
        let first = skills
            .next()
            .ok_or_else(|| Failure::new("No plugin manifest or Agent Skills files found"))?;
        let folders = first.split('/').rev().skip(1).find(|name| !name.is_empty());
        let inferred = folders.filter(|_| skills.next().is_none());
        let fallback = fallback.map(js::trim).filter(|name| !name.is_empty());
        let name = fallback.or(inferred).unwrap_or("skills").to_lowercase();
        let mut plain = String::with_capacity(name.len());
        let mut is_gap = false;
        for one in name.chars() {
            let is_known = matches!(one, 'a'..='z' | '0'..='9' | '.' | '-');
            if is_known {
                plain.push(one);
            } else if !is_gap {
                plain.push('-');
            }
            is_gap = !is_known;
        }
        let name = plain.trim_matches('-');
        let name = name.get(..64).unwrap_or(name);
        if name.is_empty() {
            let why = "Could not infer a name for this skill bundle";
            return Err(Failure::new(why));
        }
        Ok(Self {
            name: name.to_owned(),
            ..Self::default()
        })
    }
}

/// Hashes what is written to it.
struct Hash(Sha256);

impl Write for Hash {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn digest(files: &[(&str, &str)]) -> Result<String, Failure> {
    let mut hash = Hash(Sha256::new());
    serde_json::to_writer(&mut hash, files)?;
    Ok(format!("sha256:{}", hex::encode(hash.0.finalize())))
}

fn gather(files: Vec<File>) -> Result<Files, Failure> {
    if files.len() > MOST_LISTED {
        return Err(Failure::new(TOO_MANY_FILES));
    }
    let has_manifest = files.iter().any(|file| MANIFESTS.contains(&&*file.path));
    let most = match has_manifest {
        true => MOST_BYTES,
        false => MOST_CATALOG_BYTES,
    };
    let mut all = Files::with_capacity(files.len());
    let mut bytes = 0;
    for file in files {
        check_path(&file.path).map_err(Failure::new)?;
        let is_missing = matches!(&*file.content, TOO_LARGE | LINK | NOT_READ | TO_READ);
        let size = if is_missing { 0 } else { file.content.len() };
        bytes += size;
        if size > most_bytes(&file.path) || bytes > most {
            return Err(Failure::new(TOO_MUCH));
        }
        if all.insert(file.path.clone(), file).is_some() {
            return Err(Failure::new("Plugin contains duplicate file paths"));
        }
    }
    Ok(all)
}

/// Reads a plugin from its files. `fallback` is a name for skills without a manifest.
pub fn parse(
    contract: &Contract,
    files: Vec<File>,
    commit: String,
    fallback: Option<&str>,
) -> Result<Plugin, Failure> {
    if !is_commit(&commit) {
        let why = "Plugin requires a full resolved commit SHA";
        return Err(Failure::new(why));
    }
    let files = gather(files)?;
    let paths = || files.keys().map(String::as_str);
    let mut skipped = Vec::new();
    let found = MANIFESTS.iter().find(|path| files.contains_key(**path));
    if found.is_none() && paths().any(is_hidden_manifest) {
        return Err(Failure::new("Unsupported plugin manifest"));
    }
    let mut has_schema = false;
    let (format, manifest) = if let Some(path) = found {
        let text = files.get(*path).map(|file| &*file.content);
        let manifest: Value =
            js::parse_json(text.unwrap_or_default()).map_err(|error| not_json(&error))?;
        let Value::Object(fields) = manifest else {
            return Err(Failure::new("Plugin manifest must be an object"));
        };
        let format = match *path {
            ".cursor-plugin/plugin.json" => Format::Cursor,
            ".grok-plugin/plugin.json" => Format::Grok,
            ".claude-plugin/plugin.json" => Format::Claude,
            ".codex-plugin/plugin.json" => Format::Codex,
            _ => Format::AgentPlugins,
        };
        if format == Format::AgentPlugins {
            let schema = fields.get("$schema").and_then(Value::as_str);
            if !schema.is_some_and(|schema| SCHEMAS.contains(&schema)) {
                return Err(Failure::new("Unsupported Agent Plugins schema"));
            }
            has_schema = true;
        }
        let manifest = Manifest::read(&fields);
        let manifest =
            manifest.ok_or_else(|| Failure::new("Plugin manifest has invalid metadata or name"))?;
        let is_known = |key: &str| matches!(key, "$schema" | "extensions") || FIELDS.contains(&key);
        let fields = rakazo_contract::value::Value::from(Value::Object(fields));
        let fields = fields.as_object().into_iter();
        for key in fields.flat_map(|fields| fields.keys()) {
            if has_schema && !is_known(key) {
                skipped.push(Skipped {
                    kind: "unsupported_field",
                    name: key.to_owned(),
                    reason: "Unknown manifest field ignored".into(),
                });
            }
        }
        (format, manifest)
    } else {
        (Format::Skills, Manifest::of_skills(&files, fallback)?)
    };
    let has_manifest = format != Format::Skills;
    if has_manifest {
        skipped.extend(editor_only(paths()).into_iter().map(|name| Skipped {
            kind: "editor_only",
            name,
            reason: "Runs only inside an editor".into(),
        }));
    }
    let links = files.values();
    let links = links.filter(|file| &*file.content == LINK && is_part(&file.path));
    skipped.extend(links.map(|file| Skipped {
        kind: "skill_invalid",
        name: file.path.clone(),
        reason: "Links and submodules are not supported".into(),
    }));
    let all = skills::collect(&files, has_manifest, &mut skipped);
    let (builtins, mut skills): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|skill| crate::skills::is_builtin(&skill.name));
    skills.sort_by(|one, other| js::compare(&one.name, &other.name));

    let mut sorted: Vec<&File> = files.values().collect();
    sorted.sort_by(|one, other| js::compare(&one.path, &other.path));
    let names = sorted.iter().map(|file| {
        let blob = file.blob.as_ref().filter(|blob| !blob.is_empty());
        blob.map(|blob| format!("blob:{blob}"))
    });
    let names: Vec<Option<String>> = names.collect();
    let contents = sorted.iter().map(|file| (&*file.path, &*file.content));
    let contents: Vec<(&str, &str)> = contents.collect();
    let named = contents.iter().zip(&names);
    let named = named.map(|((path, content), name)| (*path, name.as_deref().unwrap_or(content)));
    let named: Vec<(&str, &str)> = named.collect();
    let is_whole = contents.iter().all(|(_, content)| *content != TO_READ);
    let old_digest = match names.iter().any(Option::is_some) && is_whole {
        true => Some(digest(&contents)?),
        false => None,
    };
    let servers = match has_manifest {
        true => servers::collect(contract, &files, has_schema, &mut skipped),
        false => Vec::new(),
    };
    Ok(Plugin {
        format,
        name: manifest.name,
        version: manifest.version,
        description: description(manifest.description.as_deref()),
        author: manifest.author,
        homepage: manifest.homepage,
        repository: manifest.repository,
        license: manifest.license,
        keywords: manifest.keywords,
        digest: digest(&named)?,
        old_digest,
        commit,
        skills,
        servers,
        skipped,
        builtins: builtins.into_iter().map(|skill| skill.name).collect(),
    })
}
