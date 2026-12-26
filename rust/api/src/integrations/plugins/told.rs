//! Why a plugin could not be read, in words for whoever gave its address. Mirrors
//! `packages/adapters/src/integrations/{plugin-source,plugin-preview}.ts`.

use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;

use super::github::{NOT_JSON, TOO_MANY_FILES, TOO_MUCH, WRONG_PIN};

const TOO_BIG_REPOSITORY: &str =
    "This repository is too large to read from GitHub. Host the plugin in a smaller repository.";
const TOO_BIG_PLUGIN: &str =
    "This plugin exceeds the size limit. Link to a smaller plugin or skill subfolder.";
const NOTHING_FOUND: &str =
    "No plugin.json or SKILL.md found in this repository. Point to a folder that contains one.";

const TOLD: [(&str, &str); 21] = [
    (
        "Plugin source must be an HTTPS git URL",
        "Enter a public GitHub URL, like https://github.com/owner/repo.",
    ),
    (
        "Plugin source must use HTTPS",
        "Enter a public GitHub URL starting with https://.",
    ),
    (
        "Plugin source must not contain credentials",
        "Remove any username or password from the GitHub URL.",
    ),
    (
        "Plugin source must not contain a query or custom port",
        "Remove query parameters or port numbers from the GitHub URL.",
    ),
    (
        "Plugin source must identify an owner and repository",
        "Enter a GitHub repository URL with an owner and repo name (https://github.com/owner/repo).",
    ),
    (
        "Plugin ref is invalid",
        "The branch, tag, or commit in that URL is not valid.",
    ),
    (
        "Plugin paths must stay inside the plugin directory",
        "The subfolder path in that URL is not valid.",
    ),
    (
        "Only public github.com plugin sources are supported right now",
        "Only public github.com repositories are supported.",
    ),
    (
        TOO_MANY_FILES,
        "This repository has too many files. Link directly to a plugin or skill subfolder (e.g. /tree/main/my-plugin).",
    ),
    ("Plugin repository tree is incomplete", TOO_BIG_REPOSITORY),
    (
        "Skill catalog has too many skills",
        "This repository has too many skills. Link directly to a smaller subfolder.",
    ),
    ("Plugin file is too large", TOO_BIG_PLUGIN),
    (TOO_MUCH, TOO_BIG_PLUGIN),
    ("Response is too large", TOO_BIG_REPOSITORY),
    (
        "No plugin manifest or Agent Skills files found",
        NOTHING_FOUND,
    ),
    (
        "Unsupported plugin manifest",
        "Unsupported plugin manifest. Expected plugin.json (Agent Plugins, Claude, Cursor, Codex, or Grok) or SKILL.md files.",
    ),
    (
        "Unsupported Agent Plugins schema",
        "Unsupported plugin.json schema version.",
    ),
    (
        "Plugin manifest must be an object",
        "The plugin.json manifest must be a JSON object.",
    ),
    (
        "Plugin manifest has invalid metadata or name",
        "The plugin.json manifest has an invalid name or metadata.",
    ),
    (
        "Could not infer a name for this skill bundle",
        "Could not determine a name for this skill bundle.",
    ),
    (
        WRONG_PIN,
        "The commit SHA in that URL did not match the repository.",
    ),
];

/// The status in the first "HTTP" with three digits after it.
fn status(message: &str) -> Option<&str> {
    let mut found = message.match_indices("HTTP ");
    found.find_map(|(at, _)| {
        let digits = message.get(at + 5..at + 8)?;
        digits
            .bytes()
            .all(|one| one.is_ascii_digit())
            .then_some(digits)
    })
}

/// What helps them, or `otherwise` where the reason would tell nothing or too much.
pub fn told(failure: &Failure, otherwise: &'static str) -> &'static str {
    let message = failure.message.as_str();
    if failure.is(LATE) {
        return "Timed out while reading from GitHub. Try again.";
    }
    if failure.is(NOT_JSON) {
        return "A JSON file in this plugin is not valid JSON.";
    }
    if let Some((_, told)) = TOLD.iter().find(|(known, _)| *known == message) {
        return told;
    }
    let folder = message.strip_prefix("Plugin subdirectory \"");
    if folder.is_some_and(|folder| folder.ends_with("\" not found")) {
        return "The requested subfolder was not found in this repository.";
    }
    match status(message) {
        Some("404") => {
            "Repository or branch not found. Make sure it is a public GitHub repository."
        }
        Some("403" | "429") => "GitHub rate-limited this request. Try again in a few minutes.",
        _ => otherwise,
    }
}

/// Whether trying again may help, as this says nothing about the plugin.
pub fn passes(failure: &Failure) -> bool {
    if failure.is(LATE) {
        return true;
    }
    let message = failure.message.as_str();
    let is_busy = |status: &str| matches!(status, "403" | "408" | "429") || status.starts_with('5');
    let lower = message.to_ascii_lowercase();
    let signs = [
        "fetch failed",
        "time out",
        "timed out",
        "timeout",
        "timedout",
        "aborted",
        "econn",
        "enotfound",
        "eai_again",
    ];
    status(message).is_some_and(is_busy) || signs.iter().any(|sign| lower.contains(sign))
}
