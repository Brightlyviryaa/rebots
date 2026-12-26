//! JavaScript's regular expressions, over text counted in UTF-16 units as there.

use std::ops::Range;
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

    /// Where each match is.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.groups(text, 0)
    }

    /// What this group holds in each match where it is part of it.
    pub fn every<'a>(&self, text: &'a str, group: usize) -> Vec<&'a str> {
        let ranges = self.groups(text, group).into_iter();
        ranges.filter_map(|range| text.get(range)).collect()
    }

    /// The text without what matches.
    pub fn without(&self, text: &str) -> String {
        let mut kept = String::with_capacity(text.len());
        let mut end = 0;
        for range in self.ranges(text) {
            kept.push_str(text.get(end..range.start).unwrap_or_default());
            end = range.end;
        }
        kept.push_str(text.get(end..).unwrap_or_default());
        kept
    }

    /// The text with each match replaced by what this group of it holds, if any, and then this.
    pub fn replaced(&self, text: &str, group: Option<usize>, with: &str) -> String {
        let kept = group.map(|group| self.groups(text, group));
        let mut all = String::with_capacity(text.len());
        let mut end = 0;
        for (index, range) in self.ranges(text).into_iter().enumerate() {
            all.push_str(text.get(end..range.start).unwrap_or_default());
            let kept = kept.as_ref().and_then(|kept| kept.get(index));
            all.push_str(
                kept.and_then(|kept| text.get(kept.clone()))
                    .unwrap_or_default(),
            );
            all.push_str(with);
            end = range.end;
        }
        all.push_str(text.get(end..).unwrap_or_default());
        all
    }

    fn groups(&self, text: &str, group: usize) -> Vec<Range<usize>> {
        let Some(compiled) = self.compiled() else {
            return Vec::new();
        };
        let text = plain(text);
        let found = compiled.find_iter(&text);
        found.filter_map(|found| found.group(group)).collect()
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
