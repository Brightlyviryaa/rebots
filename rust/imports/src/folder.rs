//! Finds the home of an agent among files, and reads its settings.

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use rakazo_contract::value::Object;
use rakazo_core::js::trim;

use crate::dotenv::{self, Variables};
use crate::plan::Source;
use crate::{Files, config, hermes, openclaw, skill};

pub const OPENCLAW_CONFIG: &str = "openclaw.json";
pub const HERMES_CONFIG: &str = "config.yaml";
pub const JOBS: &str = "cron/jobs.json";
const ENV: &str = ".env";
const AUTH: &str = "auth.json";
/// The skills Hermes installed itself, one `name:hash` a line.
const MANIFEST: &str = "skills/.bundled_manifest";

fn is_config(path: &str) -> bool {
    matches!(
        path,
        OPENCLAW_CONFIG | HERMES_CONFIG | JOBS | ENV | AUTH | MANIFEST
    )
}

/// Files in the root of a home that are read, or that tell whose home it is.
fn is_of_home(path: &str) -> bool {
    openclaw::FILES.contains(&path) || hermes::FILES.contains(&path)
}

/// A path that starts with one of these has no folder around it.
fn is_source_folder(name: &str) -> bool {
    matches!(name, "skills" | "memory" | "memories" | ".agents")
}

fn is_workspace(folder: &str) -> bool {
    let rest = folder.strip_prefix("workspace");
    rest.is_some_and(|rest| rest.is_empty() || (rest.len() > 1 && rest.starts_with('-')))
}

/// Folders of sessions, logs, schedules or credentials, which are never read.
pub fn is_private(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default();
    matches!(first, "sessions" | "logs" | "cron" | "credentials")
}

fn is_candidate(path: &str) -> bool {
    is_config(path)
        || (!is_private(path)
            && (is_of_home(path) || openclaw::is_daily(path) || skill::is_path(path)))
}

/// Whether this is a file of an agent, below any folders, and not one of its settings.
pub fn is_known(path: &str) -> bool {
    let starts = path.match_indices('/').map(|(at, _)| at + 1);
    let mut tails = [0]
        .into_iter()
        .chain(starts)
        .filter_map(|at| path.get(at..));
    tails.any(|tail| is_candidate(tail) && !is_config(tail))
}

/// Which files belong to a home, by their paths in it.
struct Chosen<'a> {
    /// The folder's name, where the paths were in one.
    root: &'a str,
    /// The path in the home, by the path the file was sent under.
    files: IndexMap<&'a str, &'a str>,
}

/// Choosing an OpenClaw home takes its `workspace`, or the only `workspace-<name>` there is, with
/// the skills and settings next to it. Skills of the workspace win over those.
fn choose<'a>(paths: &[&'a str], builtin: &HashSet<String>) -> Chosen<'a> {
    let is_wanted = |path: &str| {
        let folder = path.rsplit('/').nth(1).unwrap_or_default();
        is_candidate(path) && !(skill::is_path(path) && builtin.contains(&folder.to_lowercase()))
    };
    let first = paths
        .first()
        .and_then(|path| path.split('/').next())
        .unwrap_or_default();
    let within = |path: &&'a str| path.strip_prefix(first)?.strip_prefix('/');
    let is_shared = !first.is_empty()
        && !is_source_folder(first)
        && paths.iter().all(|path| within(path).is_some());
    let home: Vec<(&str, &str)> = paths
        .iter()
        .map(|path| (*path, within(path).filter(|_| is_shared).unwrap_or(path)))
        .collect();
    let split = |path: &'a str| path.split_once('/').unwrap_or((path, ""));
    let workspaces: IndexSet<&str> = home
        .iter()
        .map(|(_, path)| split(path))
        .filter(|(folder, rest)| is_workspace(folder) && is_candidate(rest))
        .map(|(folder, _)| folder)
        .collect();
    let has_own = home
        .iter()
        .any(|(_, path)| is_of_home(path) || path.starts_with("memories/"));
    if has_own || workspaces.is_empty() {
        return Chosen {
            root: if is_shared { first } else { "" },
            files: home
                .into_iter()
                .filter(|(_, path)| is_wanted(path))
                .collect(),
        };
    }
    let workspace = match workspaces.first() {
        _ if workspaces.contains("workspace") => "workspace",
        Some(only) if workspaces.len() == 1 => only,
        _ => {
            return Chosen {
                root: if is_shared { first } else { "" },
                files: IndexMap::new(),
            };
        }
    };
    let mut files: IndexMap<&str, &str> = home
        .iter()
        .map(|(path, inside)| (*path, split(inside)))
        .filter(|(_, (folder, rest))| *folder == workspace && is_wanted(rest))
        .map(|(path, (_, rest))| (path, rest))
        .collect();
    let used: HashSet<&str> = files.values().copied().collect();
    for (path, inside) in home {
        let is_skill = inside.starts_with("skills/") && skill::is_path(inside);
        if (is_skill || is_config(inside)) && !used.contains(inside) {
            files.insert(path, inside);
        }
    }
    Chosen {
        root: workspace,
        files,
    }
}

/// The names of the skills in a manifest, lower case.
pub(crate) fn builtin(manifest: &str) -> HashSet<String> {
    let names = manifest
        .split('\n')
        .map(|line| line.split(':').next().unwrap_or_default());
    let names = names.map(|name| trim(name).to_lowercase());
    names.filter(|name| !name.is_empty()).collect()
}

/// What a file of settings holds.
#[derive(Debug, Default)]
pub enum Config {
    #[default]
    Missing,
    Unreadable,
    Read(Object),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    OpenClaw,
    Hermes,
}

impl Home {
    pub fn source(self) -> Source {
        match self {
            Self::OpenClaw => Source::OpenClaw,
            Self::Hermes => Source::Hermes,
        }
    }

    /// The file its settings are in.
    pub fn config(self) -> &'static str {
        match self {
            Self::OpenClaw => OPENCLAW_CONFIG,
            Self::Hermes => HERMES_CONFIG,
        }
    }
}

/// The home of an agent. Keys are read only where the person wants them imported.
pub struct Folder {
    pub home: Home,
    pub root: String,
    /// Its files by their paths in it, without settings.
    pub(crate) files: Files,
    pub(crate) config: Config,
    /// The scheduled jobs, as they were written.
    pub(crate) jobs: Option<String>,
    pub(crate) builtin: HashSet<String>,
    pub(crate) secrets: Option<Secrets>,
}

/// Files that hold keys.
#[derive(Default)]
pub(crate) struct Secrets {
    pub env: Variables,
    pub auth: Object,
}

impl Folder {
    pub fn read(files: &Files, with_secrets: bool) -> Option<Self> {
        let paths: Vec<&str> = files.keys().map(String::as_str).collect();
        let mut chosen = choose(&paths, &HashSet::new());
        let given = |chosen: &Chosen<'_>, wanted: &str| {
            let (path, _) = chosen.files.iter().find(|(_, path)| **path == wanted)?;
            files.get(*path).cloned()
        };
        let builtin = given(&chosen, MANIFEST).map(|manifest| builtin(&manifest));
        if let Some(builtin) = &builtin {
            chosen = choose(&paths, builtin);
        }
        let own: Files = chosen
            .files
            .iter()
            .filter(|(_, path)| !is_config(path))
            .filter_map(|(path, inside)| Some(((*inside).to_owned(), files.get(*path)?.clone())))
            .collect();
        let hermes_config = given(&chosen, HERMES_CONFIG);
        let is_hermes = chosen.root == ".hermes"
            || hermes_config.is_some()
            || hermes::SIGNS.iter().any(|path| own.contains_key(*path));
        let home = if is_hermes {
            Home::Hermes
        } else if own.keys().any(|path| path.ends_with(".md")) {
            Home::OpenClaw
        } else {
            return None;
        };
        let config = match home {
            Home::Hermes => hermes_config.map(|text| config::yaml(&text)),
            Home::OpenClaw => given(&chosen, OPENCLAW_CONFIG).map(|text| config::json(&text)),
        };
        let secrets = || Secrets {
            env: dotenv::read(&given(&chosen, ENV).unwrap_or_default()),
            auth: given(&chosen, AUTH)
                .and_then(|text| config::json(&text))
                .unwrap_or_default(),
        };
        Some(Self {
            home,
            root: chosen.root.into(),
            config: match config {
                None => Config::Missing,
                Some(None) => Config::Unreadable,
                Some(Some(config)) => Config::Read(config),
            },
            jobs: given(&chosen, JOBS),
            builtin: builtin.unwrap_or_default(),
            secrets: with_secrets.then(secrets),
            files: own,
        })
    }
}
