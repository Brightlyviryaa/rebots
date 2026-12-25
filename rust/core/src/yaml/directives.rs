//! The `%YAML` and `%TAG` lines before a document. As `doc/directives.js` does.

use crate::js;

const PREFIX: &str = "tag:yaml.org,2002:";

#[derive(Clone)]
pub struct Directives {
    /// Whether the document is written in YAML 1.1.
    pub is_old: bool,
    tags: Vec<(String, String)>,
    ends_at_next: bool,
}

impl Default for Directives {
    fn default() -> Self {
        Self {
            is_old: false,
            tags: vec![("!!".into(), PREFIX.into())],
            ends_at_next: false,
        }
    }
}

/// A tag's name, and what is wrong with it.
type Named = Result<Option<String>, (Option<String>, String)>;

impl Directives {
    /// The directives of the document that starts here. In YAML 1.2 they hold for that one only.
    pub fn at_document(&mut self) -> Self {
        let own = self.clone();
        if self.is_old {
            self.ends_at_next = true;
        } else {
            *self = Self::default();
        }
        own
    }

    pub fn add(&mut self, line: &str, mut wrong: impl FnMut(usize, String)) {
        if self.ends_at_next {
            *self = Self {
                is_old: true,
                ..Self::default()
            };
        }
        let mut words = js::trim(line)
            .split([' ', '\t'])
            .filter(|one| !one.is_empty());
        let name = words.next().unwrap_or_default();
        let words: Vec<_> = words.collect();
        match (name, words.as_slice()) {
            ("%TAG", [handle, prefix, rest @ ..]) => {
                if !rest.is_empty() {
                    wrong(0, "%TAG directive should contain exactly two parts".into());
                }
                self.tags.retain(|(known, _)| known != handle);
                self.tags.push(((*handle).into(), (*prefix).into()));
            }
            ("%TAG", _) => wrong(0, "%TAG directive should contain exactly two parts".into()),
            ("%YAML", ["1.1"]) => self.is_old = true,
            ("%YAML", ["1.2"]) => self.is_old = false,
            ("%YAML", [version]) => {
                let is_version = version.split_once('.').is_some_and(|(major, minor)| {
                    [major, minor].iter().all(|part| {
                        !part.is_empty() && part.bytes().all(|one| one.is_ascii_digit())
                    })
                });
                if !is_version {
                    wrong(6, format!("Unsupported YAML version {version}"));
                }
            }
            ("%YAML", _) => wrong(0, "%YAML directive should contain exactly one part".into()),
            _ => {}
        }
    }

    pub fn tag_name(&self, source: &str) -> Named {
        if source == "!" {
            return Ok(Some("!".into()));
        }
        if let Some(verbatim) = source.strip_prefix("!<") {
            let mut letters = verbatim.chars();
            let ends = letters.next_back() == Some('>');
            let verbatim = letters.as_str().to_owned();
            if verbatim == "!" || verbatim == "!!" {
                let message = format!("Verbatim tags aren't resolved, so {source} is invalid.");
                return Err((None, message));
            }
            return if ends {
                Ok(Some(verbatim))
            } else {
                Err((Some(verbatim), "Verbatim tags must end with a >".into()))
            };
        }
        let (handle, suffix) = source.split_at(source.rfind('!').map_or(0, |at| at + 1));
        let missing = suffix
            .is_empty()
            .then(|| format!("The {source} tag has no suffix"));
        let prefix = self.tags.iter().find(|(known, _)| known == handle);
        let (name, message) = match prefix {
            Some((_, prefix)) => match js::decode_component(suffix) {
                Some(suffix) => (Some(format!("{prefix}{suffix}")), None),
                None => (None, Some("URIError: URI malformed".into())),
            },
            None if handle == "!" => (Some(source.into()), None),
            None => (None, Some(format!("Could not resolve tag: {source}"))),
        };
        match missing.or(message) {
            Some(message) => Err((name, message)),
            None => Ok(name),
        }
    }
}
