//! What the files of a plugin are, by where they are. Mirrors
//! `packages/adapters/src/integrations/plugin-skill-resources.ts` and the rules about paths in
//! `plugin-connectors.ts` beside it.

use std::collections::HashSet;

pub const SKILL: &str = "SKILL.md";
/// What each app calls its manifest. The first one a plugin has is the one that is read.
pub const MANIFESTS: [&str; 5] = [
    "plugin.json",
    ".cursor-plugin/plugin.json",
    ".grok-plugin/plugin.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
];
pub const SERVERS: [&str; 2] = ["mcp.json", ".mcp.json"];

pub const MOST_FILE_BYTES: usize = 100_000;
/// Scripts and references beside a skill may be larger.
pub const MOST_RESOURCE_BYTES: usize = 512_000;

const TEXT: [&str; 7] = ["md", "mdx", "txt", "json", "yaml", "yml", "csv"];
const RESOURCES: &[&str] = &[
    "md",
    "mdx",
    "txt",
    "json",
    "jsonc",
    "json5",
    "jsonl",
    "yaml",
    "yml",
    "csv",
    "tsv",
    "toml",
    "ini",
    "cfg",
    "conf",
    "xml",
    "html",
    "css",
    "scss",
    "py",
    "sh",
    "bash",
    "zsh",
    "js",
    "mjs",
    "cjs",
    "jsx",
    "ts",
    "mts",
    "cts",
    "tsx",
    "rb",
    "go",
    "rs",
    "php",
    "pl",
    "lua",
    "ps1",
    "bat",
    "cmd",
    "sql",
    "r",
    "m",
    "swift",
    "java",
    "kt",
    "scala",
    "c",
    "h",
    "cpp",
    "hpp",
    "cs",
    "ipynb",
    "sv",
    "v",
    "vhd",
    "vhdl",
    "xdc",
    "tcl",
    "overlay",
    "service",
    "timer",
    "tmpl",
    "example",
    "lock",
    "dockerfile",
];
const NAMED_RESOURCES: [&str; 9] = [
    "authors",
    "changelog",
    "contributing",
    "copying",
    "dockerfile",
    "license",
    "makefile",
    "notice",
    "readme",
];

fn ends_with(path: &str, known: &[&str]) -> bool {
    let end = path.rsplit_once('.').map(|(_, end)| end);
    end.is_some_and(|end| known.iter().any(|known| end.eq_ignore_ascii_case(known)))
}

/// The one name between `before` and `after`.
fn between<'a>(path: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let name = path.strip_prefix(before)?.strip_suffix(after)?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

pub fn is_manifest(path: &str) -> bool {
    MANIFESTS.contains(&path)
}

/// A manifest of an app that is not known here.
pub fn is_hidden_manifest(path: &str) -> bool {
    between(path, ".", "-plugin/plugin.json").is_some()
}

pub fn is_skill(path: &str) -> bool {
    let folder = path.strip_prefix("skills/");
    let folder = folder.or_else(|| path.strip_prefix(".agents/skills/"));
    path == SKILL
        || between(path, "", "/SKILL.md").is_some()
        || folder.is_some_and(|folder| between(folder, "", "/SKILL.md").is_some())
}

/// A skill where a plugin with a manifest keeps them.
pub fn is_plugin_skill(path: &str) -> bool {
    between(path, "skills/", "/SKILL.md").is_some()
}

pub fn is_agent(path: &str) -> bool {
    between(path, "agents/", ".md").is_some()
}

/// The name of a command. What starts with an underscore beside them is a note they share.
pub fn command(path: &str) -> Option<&str> {
    between(path, "commands/", ".md").filter(|name| !name.starts_with('_'))
}

/// A file beside a skill of a plugin with a manifest.
pub fn is_companion(path: &str) -> bool {
    let inside = path.strip_prefix("skills/");
    let inside = inside.and_then(|path| path.split_once('/'));
    inside.is_some_and(|(folder, file)| !folder.is_empty() && !file.is_empty() && file != SKILL)
}

/// The skill's folder with its slash, or nothing for one at the top.
pub fn folder(skill: &str) -> &str {
    skill.strip_suffix(SKILL).unwrap_or_default()
}

pub fn is_within(path: &str, folder: &str) -> bool {
    if folder.is_empty() {
        path != SKILL
    } else {
        path.starts_with(folder)
    }
}

/// Whether a file belongs to this skill and to none in a folder further inside.
pub fn is_owned(path: &str, skill: &str, skills: &HashSet<&str>) -> bool {
    let folder = folder(skill);
    if path == skill || !is_within(path, folder) {
        return false;
    }
    let mut above = path;
    while let Some((next, _)) = above.rsplit_once('/') {
        if next.len() < folder.len() {
            break;
        }
        if skills.contains(format!("{next}/{SKILL}").as_str()) {
            return false;
        }
        above = next;
    }
    true
}

/// What is read as text beside a skill. Nothing of it is ever run here.
pub fn is_resource(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    let first = path.split('/').next().unwrap_or_default();
    ends_with(path, RESOURCES)
        || NAMED_RESOURCES.contains(&name.to_lowercase().as_str())
        || (!name.contains('.') && matches!(first, "references" | "scripts" | "templates"))
}

pub fn most_bytes(path: &str) -> usize {
    let is_component = is_manifest(path)
        || SERVERS.contains(&path)
        || is_skill(path)
        || is_agent(path)
        || command(path).is_some();
    if !is_component && is_resource(path) {
        MOST_RESOURCE_BYTES
    } else {
        MOST_FILE_BYTES
    }
}

/// What is downloaded of a plugin with a manifest. Everything else is only listed.
pub fn is_component(path: &str) -> bool {
    is_manifest(path)
        || SERVERS.contains(&path)
        || is_plugin_skill(path)
        || (is_companion(path) && ends_with(path, &TEXT))
        || is_agent(path)
        || command(path).is_some()
}

/// A part of its own (a skill's folder, an agent, a command or a list of servers), so that one
/// that is only a link is missed.
pub fn is_part(path: &str) -> bool {
    let mut manifest = path.strip_suffix("/plugin.json").into_iter();
    let in_folder = ["skills/", "agents/", "commands/"];
    let is_folder = |path: &str| {
        between(path, ".", "-plugin")
            .is_some_and(|name| name.bytes().all(|one| matches!(one, b'a'..=b'z' | b'-')))
    };
    in_folder
        .iter()
        .any(|folder| between(path, folder, "").is_some())
        || SERVERS.contains(&path)
        || path == "plugin.json"
        || is_folder(path)
        || manifest.any(is_folder)
}

/// What runs only inside an editor or on the host.
pub fn editor_only<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for path in paths {
        let first = path.split('/').next().unwrap_or_default();
        let part = match first {
            "rules" | "hooks" | "automations" => format!("{first}/"),
            _ if path == ".lsp.json" => path.to_owned(),
            _ => continue,
        };
        if !found.contains(&part) {
            found.push(part);
        }
    }
    found.sort();
    found
}
