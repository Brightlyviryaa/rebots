//! Reads agents of other assistants, so that they can become bots here: an OpenClaw or Hermes home,
//! a document an assistant wrote about itself, a Grok Bot's export and the export of a Rakazo bot.
//! Mirrors `packages/core/src/agent-import` and
//! `packages/adapters/src/bots/agent-import-settings.ts`.
//!
//! What is imported is text someone else wrote. Nothing here follows it, keeps it or sends it.

pub mod combined;
mod config;
mod document;
mod dotenv;
mod folder;
mod grok;
mod hermes;
pub mod leftovers;
pub mod names;
mod openclaw;
pub mod plan;
mod rakazo;
mod routines;
pub mod selection;
mod servers;
pub mod settings;
pub mod skill;
mod stock;
mod text;
mod triggers;
mod workspace;

pub use folder::Folder;
pub use plan::{Plan, Source};
pub use servers::Server;
pub use triggers::{Available, Trigger};

use indexmap::IndexMap;
use rakazo_contract::Contract;

use folder::Home;
use settings::{Providers, Settings};

/// The one path a Grok Bot import sends.
pub const GROK_EXPORT: &str = "grok-bot-export.json";
/// The one path a Rakazo bot import sends.
pub const RAKAZO_EXPORT: &str = "rakazo-bot-export.json";
pub const NOTHING_FOUND: &str = "No OpenClaw, Hermes or agent document found.";

const LONGEST_NAME: usize = 80;
const LONGEST_DESCRIPTION: usize = 4000;
/// How long a file may be, in UTF-16 units.
const LONGEST_FILE: usize = 100_000;
const LONGEST_PATH: usize = 300;
const LONGEST_MESSAGE: usize = 100_000;
const MOST_WORKSPACE_FILES: usize = 50;

/// Files by the path they were sent under.
pub type Files = IndexMap<String, String>;
/// The names of the files next to each `SKILL.md`, by its path.
pub type Siblings = IndexMap<String, Vec<String>>;

/// An agent that was found.
pub struct Found {
    /// What it offers without its settings, as those need to know more of this server.
    pub plan: Plan,
    origin: Origin,
}

enum Origin {
    Folder(Box<Folder>),
    Document,
    Grok(Box<grok::Bot>),
    Rakazo(rakazo::Export),
}

impl Found {
    /// Its settings. None where the source has none.
    pub fn settings(
        &self,
        contract: &Contract,
        available: &Available,
        providers: &dyn Providers,
        may_run: &dyn Fn(&str) -> bool,
    ) -> Option<Settings> {
        match &self.origin {
            Origin::Folder(folder) => {
                Some(settings::of_folder(folder, contract, providers, may_run))
            }
            Origin::Document => None,
            Origin::Grok(bot) => Some(grok::settings(bot, contract, available)),
            Origin::Rakazo(export) => Some(rakazo::settings(export)),
        }
    }
}

/// What these files hold, or nothing where that is no agent. Files with keys are looked at only
/// where someone wants their keys imported.
pub fn read(
    contract: &Contract,
    files: &Files,
    siblings: &Siblings,
    available: &Available,
    with_keys: bool,
) -> Option<Found> {
    let only = files.first().filter(|_| files.len() == 1);
    let (source, parsed, origin) = match only {
        Some((path, content)) if path == GROK_EXPORT => {
            let bot = grok::read(content)?;
            let parsed = grok::parse(&bot, available);
            if parsed.is_empty()
                && parsed.workspace_files.is_empty()
                && bot.routines.is_empty()
                && bot.apps.is_empty()
            {
                return None;
            }
            (Source::Grok, parsed, Origin::Grok(Box::new(bot)))
        }
        Some((path, content)) if path == RAKAZO_EXPORT => {
            let export = rakazo::read(contract, content)?;
            let parsed = rakazo::parse(&export);
            (Source::Rakazo, parsed, Origin::Rakazo(export))
        }
        // A known file of an agent is read as one even when its text has a document's headings.
        Some((path, content)) if !folder::is_known(path) && document::is_one(content) => {
            (Source::Document, document::parse(content), Origin::Document)
        }
        _ => {
            let folder = Folder::read(files, with_keys)?;
            let parsed = match folder.home {
                Home::Hermes => hermes::parse(&folder, siblings),
                Home::OpenClaw => openclaw::parse(&folder, siblings),
            };
            if parsed.is_empty() {
                return None;
            }
            (
                folder.home.source(),
                parsed,
                Origin::Folder(Box::new(folder)),
            )
        }
    };
    Some(Found {
        plan: Plan::new(source, parsed),
        origin,
    })
}
