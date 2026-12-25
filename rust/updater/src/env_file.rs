//! The deployment's `.env`, which Compose reads the image tags from.

use std::path::Path;

use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::logging::error_code;
use regress::Regex;
use rustix::fs::{Gid, Mode, OFlags, Uid};
use uuid::Uuid;

use crate::refused;

pub const IMAGE_TAG: &str = "RAKAZO_IMAGE_TAG";
pub const PREVIOUS_IMAGE_TAG: &str = "RAKAZO_IMAGE_TAG_PREVIOUS";
pub const IMAGE: &str = "RAKAZO_IMAGE";
pub const COMPUTER_IMAGE: &str = "RAKAZO_COMPUTER_IMAGE";
pub const COMPUTER_TAG: &str = "RAKAZO_COMPUTER_IMAGE_TAG";
pub const PREVIOUS_COMPUTER_TAG: &str = "RAKAZO_COMPUTER_IMAGE_TAG_PREVIOUS";

/// One assignment with all of its value, so nothing inside a quoted value of several lines is taken
/// for an assignment.
const ASSIGNMENT: &str = r#"^(\uFEFF?)[^\S\r\n]*(?:export[^\S\r\n]+)?([\w.-]+)[^\S\r\n]*(?:=[^\S\r\n]*|:[^\S\r\n]+)(?:'(?:\\[\s\S]|[^'\\])*'|"(?:\\[\s\S]|[^"\\])*"|`(?:\\[\s\S]|[^`\\])*`|[^\r\n]*)[^\r\n]*"#;
const EXPORT: &str = r"^export\s+";
const COMMENT: &str = r"\s+#.*$";
const DOUBLE_QUOTED: &str = r#"^"((?:\\.|[^"\\])*)"\s*(?:#.*)?$"#;
const SINGLE_QUOTED: &str = r"^'((?:\\.|[^'\\])*)'\s*(?:#.*)?$";

pub type Assignments = Vec<(&'static str, String)>;

fn pattern(text: &str, flags: &str) -> Result<Regex, Failure> {
    Regex::with_flags(text, flags).map_err(|error| Failure::new(error.to_string()))
}

fn lines(contents: &str) -> impl Iterator<Item = &str> {
    let lines = contents.split('\n');
    let last = contents.matches('\n').count();
    lines.enumerate().map(move |(at, line)| {
        if at < last {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        }
    })
}

/// The value the file gives `name`, without its quotes and comment. The last assignment counts.
pub fn read(contents: &str, name: &str) -> Option<String> {
    let find = |text: &str, within: &str| pattern(text, "").ok()?.find(within);
    let mut found = None;
    for line in lines(contents) {
        let line = trim(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((assigned, value)) = line.split_once('=') else {
            continue;
        };
        let assigned = trim(assigned);
        // Compose takes `export NAME=value` too.
        let from = find(EXPORT, assigned).map_or(0, |export| export.end());
        if assigned.get(from..) != Some(name) {
            continue;
        }
        let trimmed = trim(value);
        let quoted = find(DOUBLE_QUOTED, trimmed).or_else(|| find(SINGLE_QUOTED, trimmed));
        found = Some(match quoted {
            Some(quoted) => {
                let inner = quoted.group(1).and_then(|range| trimmed.get(range));
                inner.unwrap_or_default().to_owned()
            }
            // A `#` counts only after a space, so the value keeps its leading one until here.
            None => {
                let end = find(COMMENT, value).map_or(value.len(), |comment| comment.start());
                trim(value.get(..end).unwrap_or(value)).to_owned()
            }
        });
    }
    found
}

/// The value, when there is one that is not empty.
pub fn read_filled(contents: &str, name: &str) -> Option<String> {
    read(contents, name).filter(|value| !value.is_empty())
}

/// This file is what Compose fills its services in from, so only plain values are written.
fn is_plain(value: &str) -> bool {
    value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/@+-".contains(&byte))
}

/// The file's text with these assignments, and everything else in it as it was.
pub fn assign(contents: &str, assignments: &[(&'static str, String)]) -> Result<String, Failure> {
    if let Some((name, _)) = assignments.iter().find(|(_, value)| !is_plain(value)) {
        return Err(Failure::new(format!(
            "Refusing to write the value of {name}."
        )));
    }
    let newline = if contents.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut written = Vec::new();
    let mut text = String::with_capacity(contents.len());
    let mut kept = 0;
    for found in pattern(ASSIGNMENT, "m")?.find_iter(contents) {
        let group = |at| {
            let range = found.group(at);
            range
                .and_then(|range| contents.get(range))
                .unwrap_or_default()
        };
        let own = assignments.iter().find(|(name, _)| *name == group(2));
        if let Some((name, value)) = own {
            text.push_str(contents.get(kept..found.start()).unwrap_or_default());
            text.push_str(group(1));
            text.push_str(name);
            text.push('=');
            text.push_str(value);
            kept = found.end();
            written.push(*name);
        }
    }
    text.push_str(contents.get(kept..).unwrap_or_default());
    let mut all: Vec<String> = lines(&text).map(str::to_owned).collect();
    let missing: Vec<_> = assignments
        .iter()
        .filter(|(name, _)| !written.contains(name))
        .collect();
    if !missing.is_empty() {
        while all.last().is_some_and(String::is_empty) {
            all.pop();
        }
        if !all.is_empty() {
            all.push(String::new());
        }
        all.extend(
            missing
                .iter()
                .map(|(name, value)| format!("{name}={value}")),
        );
    }
    let mut text = all.join(newline);
    if !text.ends_with(newline) {
        text.push_str(newline);
    }
    Ok(text)
}

/// A failure of a file as Node words it.
fn told(error: &std::io::Error, action: &str, path: &str) -> String {
    let text = error.to_string();
    let text = text.split(" (os error").next().unwrap_or_default();
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_ascii_lowercase());
    let text: String = first.into_iter().chain(letters).collect();
    format!("{}: {text}, {action} '{path}'", error_code(error))
}

pub async fn load(path: &str) -> Result<String, Failure> {
    match tokio::fs::read(path).await {
        Ok(contents) => Ok(String::from_utf8_lossy(&contents).into_owned()),
        Err(error) => Err(refused(format!(
            "Could not read the deployment environment file at {path}: {}",
            told(&error, "open", path)
        ))),
    }
}

/// Writes beside the file and then takes its place, so a reader sees the old text or the new one.
fn replace(path: &str, temporary: &str, contents: &str) -> Result<(), Failure> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let owner = std::fs::symlink_metadata(path)?;
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temporary)?;
        file.write_all(contents.as_bytes())?;
        let own = (
            rustix::process::getuid().as_raw(),
            rustix::process::getgid().as_raw(),
        );
        if (owner.uid(), owner.gid()) != own {
            let (uid, gid) = (Uid::from_raw(owner.uid()), Gid::from_raw(owner.gid()));
            rustix::fs::fchown(&file, Some(uid), Some(gid))?;
        }
        file.sync_all()?;
        std::fs::rename(temporary, path)?;
        // Makes the new name last through a power cut too.
        let folder = Path::new(path).parent().unwrap_or(Path::new("/"));
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        if let Ok(folder) = rustix::fs::open(folder, flags, Mode::empty()) {
            let _ = rustix::fs::fsync(folder);
        }
        Ok(())
    };
    write().map_err(|error| {
        let _ = std::fs::remove_file(temporary);
        error.into()
    })
}

pub async fn store(path: &str, assignments: Assignments) -> Result<(), Failure> {
    let current = load(path).await?;
    if !tokio::fs::symlink_metadata(path).await?.is_file() {
        return Err(refused(
            "The deployment environment must be a regular, non-symlink file.",
        ));
    }
    let contents = assign(&current, &assignments)?;
    let path = path.to_owned();
    let write = tokio::task::spawn_blocking(move || {
        let temporary = format!("{path}.rakazo-update-{}", Uuid::new_v4());
        replace(&path, &temporary, &contents)
    });
    write
        .await
        .unwrap_or_else(|_| Err(Failure::new("writing the environment file stopped")))
}
