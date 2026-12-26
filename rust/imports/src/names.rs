//! Names nothing else has yet.

use std::collections::{HashMap, HashSet};

use rakazo_core::js;

use crate::LONGEST_NAME;

/// Names that are taken, whatever their case.
#[derive(Default)]
pub struct Names {
    taken: HashSet<String>,
    /// The last number given to each name, so that a name asked for often is found at once.
    last: HashMap<String, usize>,
}

impl Names {
    pub fn taken<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            taken: names.into_iter().map(str::to_lowercase).collect(),
            last: HashMap::new(),
        }
    }

    pub fn take(&mut self, name: &str) {
        self.taken.insert(name.to_lowercase());
    }

    /// This name, or the first free one of `name-2`, `name-3` and so on before its extension. It is
    /// taken from then on.
    pub fn free(&mut self, name: &str, extension: &str) -> String {
        if self.taken.insert(name.to_lowercase()) {
            return name.into();
        }
        let has_extension = name.to_lowercase().ends_with(extension);
        let at = name.len() - if has_extension { extension.len() } else { 0 };
        let (stem, extension) = name.split_at_checked(at).unwrap_or((name, ""));
        let mut number = self.last.get(name).map_or(2, |last| last + 1);
        let free = loop {
            let end = format!("-{number}{extension}");
            let room = LONGEST_NAME.saturating_sub(js::length(&end)).max(1);
            let candidate = format!("{}{end}", js::prefix(stem, room));
            if self.taken.insert(candidate.to_lowercase()) {
                break candidate;
            }
            number += 1;
        };
        self.last.insert(name.into(), number);
        free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_goes_before_the_extension_within_the_longest_name() {
        let mut names = Names::taken(["Notes.md"]);
        assert_eq!(names.free("notes.MD", ".md"), "notes-2.MD");
        assert_eq!(names.free("NOTES.md", ".md"), "NOTES-3.md");
        assert_eq!(names.free("notes.MD", ".md"), "notes-4.MD");
        let long = "a".repeat(80);
        assert_eq!(names.free(&long, ""), long);
        assert_eq!(names.free(&long, ""), format!("{}-2", "a".repeat(78)));
    }
}
