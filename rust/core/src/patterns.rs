//! JavaScript's regular expressions, over text counted in UTF-16 units as there.

use std::sync::OnceLock;

use regress::{Match, Regex};

pub struct Pattern {
    source: &'static str,
    flags: &'static str,
    compiled: OnceLock<Option<Regex>>,
}

impl Pattern {
    pub const fn new(source: &'static str, flags: &'static str) -> Self {
        Self {
            source,
            flags,
            compiled: OnceLock::new(),
        }
    }

    fn compiled(&self) -> Option<&Regex> {
        let compile = || Regex::with_flags(self.source, self.flags).ok();
        self.compiled.get_or_init(compile).as_ref()
    }

    pub fn is_in(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    pub fn find(&self, text: &str) -> Option<Found> {
        let units: Vec<u16> = plain(text).encode_utf16().collect();
        let found = self.compiled()?.find_from_ucs2(&units, 0).next()?;
        Some(Found { units, found })
    }
}

pub struct Found {
    units: Vec<u16>,
    found: Match,
}

impl Found {
    pub fn group(&self, index: usize) -> Option<String> {
        let units = self.units.get(self.found.group(index)?)?;
        Some(String::from_utf16_lossy(units))
    }

    /// What follows the match in the text it was found in.
    pub fn rest<'a>(&self, text: &'a str) -> &'a str {
        let matched = crate::js::prefix(text, self.found.end()).len();
        text.get(matched..).unwrap_or_default()
    }
}

/// The text as patterns have to be given it, as long as it was. They would take a long s for an s
/// and the kelvin sign for a k, which ignoring case does not do in TypeScript.
pub(crate) fn plain(text: &str) -> String {
    text.replace('\u{17f}', "\u{283}")
        .replace('\u{212a}', "\u{2603}")
}
