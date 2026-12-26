//! What the export of a Rakazo bot holds, as the app sends it.

use std::collections::HashSet;

use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::js::{self, length, trim};
use rakazo_core::messages::credentials::looks_like_one;

use crate::config::items;
use crate::plan::{Instruction, Memory, Parsed, Reason, Role, Skipped, Warning};
use crate::settings::{self, Settings, is_zone};
use crate::triggers::Trigger;
use crate::{LONGEST_DESCRIPTION, LONGEST_NAME, LONGEST_PATH, grok, routines};

/// The document a new bot's memory starts with.
const INDEX: &str = "MEMORY.md";

/// The export, checked by its contract.
pub struct Export(Value);

pub fn read(contract: &Contract, content: &str) -> Option<Export> {
    let document: Value = js::parse_json(content).ok()?;
    contract.shape("import/rakazo", &document).ok().map(Export)
}

fn given<'a>(value: &'a Value, key: &str) -> &'a str {
    value.at(key).as_str().unwrap_or_default()
}

/// A routine as it is shown and saved.
struct Routine<'a> {
    name: String,
    prompt: &'a str,
    crons: Vec<String>,
    zone: &'a str,
}

impl Export {
    fn routines(&self) -> impl Iterator<Item = Routine<'_>> {
        let routines = items(&self.0, "routines").iter().enumerate();
        routines.map(|(index, routine)| {
            let name = trim(given(routine, "name"));
            // A name that looks like a key is never shown.
            let name = if name.is_empty() || looks_like_one(name) {
                format!("Routine {}", index + 1)
            } else {
                js::prefix(name, LONGEST_NAME).into()
            };
            let crons = items(routine, "crons").iter().filter_map(Value::as_str);
            Routine {
                name,
                prompt: given(routine, "prompt"),
                crons: crons.map(ToOwned::to_owned).collect(),
                zone: given(routine, "timezone"),
            }
        })
    }
}

impl Routine<'_> {
    fn has_prompt(&self) -> bool {
        !trim(self.prompt).is_empty()
    }

    /// Whether it can be created with its schedules as they are.
    fn is_schedulable(&self) -> bool {
        let is_one_shot =
            |cron: &String| rakazo_core::routines::is_one_shot(std::slice::from_ref(cron));
        !self.crons.iter().any(is_one_shot)
            && routines::has_run(self.crons.iter().map(String::as_str))
    }
}

pub(crate) fn parse(export: &Export) -> Parsed {
    let bot = export.0.at("bot");
    let mut skipped = Vec::new();
    let mut memory = Vec::new();
    let mut paths = HashSet::new();
    for document in items(&export.0, "memory") {
        let (path, content) = (given(document, "path"), given(document, "content"));
        if path == INDEX && is_untouched(content) {
            continue;
        }
        let is_fine = length(path) <= LONGEST_PATH && is_document(path);
        if is_fine && paths.insert(path) {
            memory.push(Memory::new(path, path, path, content.into()));
        } else {
            skipped.push(Skipped::new(path, Reason::InvalidFile));
        }
    }
    let mut left = Vec::new();
    for routine in export.routines() {
        if !routine.has_prompt() {
            let path = format!("routines: {}", routine.name);
            skipped.push(Skipped::new(path, Reason::Unsupported));
        } else if !routine.is_schedulable() {
            let trigger = if routine.crons.is_empty() {
                ""
            } else {
                "schedule"
            };
            left.push(grok::Routine {
                name: routine.name,
                instruction: routine.prompt.into(),
                trigger: trigger.into(),
                cron: routine.crons.join(", "),
                zone: routine.zone.into(),
                ..grok::Routine::default()
            });
        }
    }
    let (leftovers, too_long) = grok::leftovers(left.iter(), &std::collections::HashMap::new());
    skipped.extend(too_long);
    let left_out = items(&export.0, "leftOut").iter().filter_map(Value::as_str);
    skipped.extend(left_out.map(|path| Skipped::new(path, Reason::NotCopied)));
    let instructions = given(bot, "instructions");
    let instructions = (!trim(instructions).is_empty()).then(|| Instruction {
        title: "Instructions".into(),
        ..Instruction::of_file("instructions", instructions, Role::Working)
    });
    Parsed {
        name: js::prefix(given(bot, "name"), LONGEST_NAME).into(),
        description: js::prefix(given(bot, "description"), LONGEST_DESCRIPTION).into(),
        instructions: instructions.into_iter().collect(),
        memory,
        leftovers,
        skipped,
        ..Parsed::default()
    }
}

/// Whether this is what a new bot's memory starts with, whatever the bot was called then.
fn is_untouched(content: &str) -> bool {
    let name = content
        .strip_prefix("# ")
        .and_then(|rest| rest.strip_suffix("\n\n"));
    name.is_some_and(|name| !name.contains('\n'))
}

/// A path below the folder of notes, and nowhere else.
fn is_document(path: &str) -> bool {
    let mut letters = path.chars();
    let has_drive = letters
        .next()
        .is_some_and(|letter| letter.is_ascii_alphabetic())
        && letters.next() == Some(':');
    path.to_lowercase().ends_with(".md")
        && !path.contains(['\\', '\0'])
        && !has_drive
        && path.split('/').all(|name| !matches!(name, "" | "." | ".."))
}

pub(crate) fn settings(export: &Export) -> Settings {
    let routines = export.routines().enumerate();
    let routines = routines.filter(|(_, it)| it.has_prompt() && it.is_schedulable());
    let bot = export.0.at("bot");
    let look = |key: &str| bot.at(key).as_str().map(ToOwned::to_owned);
    Settings {
        routines: routines
            .map(|(index, routine)| {
                let is_zone = is_zone(routine.zone);
                settings::Routine {
                    id: format!("routine:{index}"),
                    prompt: routine.prompt.into(),
                    trigger: Trigger::Schedule(routine.crons),
                    zone: is_zone.then(|| routine.zone.into()),
                    warnings: if is_zone {
                        Vec::new()
                    } else {
                        vec![Warning::ChangedSchedule]
                    },
                    name: routine.name,
                }
            })
            .collect(),
        color: look("color"),
        avatar_set: look("avatarSet"),
        ..Settings::default()
    }
}
