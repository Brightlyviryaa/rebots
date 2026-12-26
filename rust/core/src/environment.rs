//! The process environment, with the repository's `.env` underneath it as
//! `packages/core/src/node/load-root-env.ts` loads it.

use std::collections::HashMap;
use std::path::Path;

use regress::Regex;

use crate::js::trim;
use crate::paths;

/// How many folders up from the working directory a `.env` is looked for.
const LEVELS: usize = 8;
/// The line pattern of the `dotenv` package.
const LINE: &str = r#"(?:^|^)\s*(?:export\s+)?([\w.-]+)(?:\s*=\s*?|:\s+?)(\s*'(?:\\'|[^'])*'|\s*"(?:\\"|[^"])*"|\s*`(?:\\`|[^`])*`|[^#\r\n]+)?\s*(?:#.*)?(?:$|$)"#;

#[derive(Clone, Default)]
pub struct Environment(HashMap<String, String>);

fn unquote(value: &str) -> &str {
    let inner = |quote: char| value.strip_prefix(quote)?.strip_suffix(quote);
    if value.len() < 2 {
        return value;
    }
    ['\'', '"', '`']
        .into_iter()
        .find_map(inner)
        .unwrap_or(value)
}

/// The variables a `.env` file sets, as the `dotenv` package reads them. Values are never expanded:
/// a secret may hold a `$`.
fn parse(text: &str) -> Result<HashMap<String, String>, String> {
    let line = Regex::with_flags(LINE, "m").map_err(|error| error.to_string())?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut values = HashMap::new();
    for found in line.find_iter(&text) {
        let group = |at| {
            found
                .group(at)
                .and_then(|range| text.get(range))
                .unwrap_or_default()
        };
        let written = trim(group(2));
        let mut value = unquote(written).to_owned();
        if written.starts_with('"') {
            value = value.replace("\\n", "\n").replace("\\r", "\r");
        }
        values.insert(group(1).to_owned(), value);
    }
    Ok(values)
}

impl Environment {
    pub fn process() -> Self {
        // A variable that is not text is left out; no setting can be one.
        Self(
            std::env::vars_os()
                .filter_map(|(name, value)| {
                    Some((name.into_string().ok()?, value.into_string().ok()?))
                })
                .collect(),
        )
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }

    /// What is set, by name.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Adds the nearest `.env` at or above `from`. What the process was given wins.
    pub fn load_root(&mut self, from: &Path) -> Result<(), String> {
        let is = |name: &str, value: &str| self.0.get(name).is_some_and(|own| own == value);
        // The desktop app passes everything itself and must not pick up a stray file.
        if is("NODE_ENV", "test") || is("RAKAZO_ENV_FILE", "none") {
            return Ok(());
        }
        for folder in from.ancestors().take(LEVELS) {
            let file = folder.join(".env");
            if !file.exists() {
                continue;
            }
            let text = std::fs::read_to_string(&file)
                .map_err(|error| format!("Could not read {}: {error}", file.display()))?;
            for (name, value) in parse(&text)? {
                self.0.entry(name).or_insert(value);
            }
            if let Some(data) = self.0.get_mut("DATA_DIR").filter(|data| !data.is_empty()) {
                *data = paths::resolve(&folder.to_string_lossy(), data);
            }
            break;
        }
        Ok(())
    }
}

#[cfg(test)]
impl<const N: usize> From<[(&str, &str); N]> for Environment {
    fn from(pairs: [(&str, &str); N]) -> Self {
        let own = |(name, value): (&str, &str)| (name.to_owned(), value.to_owned());
        Self(pairs.into_iter().map(own).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_forms_dotenv_reads() {
        // What dotenv 17's parse() gives for the same text.
        let text = "A=1\r\nexport B = two words # note\nC='single $A \\n'\nD=\"line\\nnext\"\n\
                    E=\n#F=1\nG: yaml\nH=\"multi\nline\"\nI=a#b\nJ=`tick 'q'`\nA=2\nK.L-M=ok\n";
        let values = parse(text).unwrap();
        let expected = [
            ("A", "2"),
            ("B", "two words"),
            ("C", "single $A \\n"),
            ("D", "line\nnext"),
            ("E", ""),
            ("G", "yaml"),
            ("H", "multi\nline"),
            ("I", "a"),
            ("J", "tick 'q'"),
            ("K.L-M", "ok"),
        ];
        assert_eq!(values.len(), expected.len());
        for (name, value) in expected {
            assert_eq!(values.get(name).map(String::as_str), Some(value), "{name}");
        }
    }

    #[test]
    fn fills_in_what_the_process_was_not_given() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            root.path().join(".env"),
            "TOKEN=file\nMORE=yes\nDATA_DIR=./data/\n",
        )
        .unwrap();
        let mut env = Environment::from([("TOKEN", "")]);
        env.load_root(&nested).unwrap();
        assert_eq!(env.get("TOKEN").as_deref(), Some(""));
        assert_eq!(env.get("MORE").as_deref(), Some("yes"));
        let data = root.path().join("data").to_string_lossy().into_owned();
        assert_eq!(env.get("DATA_DIR"), Some(data));

        let mut env = Environment::from([("RAKAZO_ENV_FILE", "none")]);
        env.load_root(&nested).unwrap();
        assert_eq!(env.get("MORE"), None);
    }
}
