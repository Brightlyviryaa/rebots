//! Which names a person can read. Mirrors `packages/core/src/bots/display-name.ts`.

use std::sync::LazyLock;

use regress::Regex;

use crate::failure::Failure;
use crate::js::trim;

struct Patterns {
    readable: Regex,
    /// Whole names that are a machine's: ids, tokens and placeholders. Never part of a name.
    opaque: [Regex; 4],
    token: Regex,
    /// Numbered words, handles and short capital runs before a number, which stay names.
    words: [Regex; 2],
}

static PATTERNS: LazyLock<Result<Patterns, regress::Error>> = LazyLock::new(|| {
    Ok(Patterns {
        readable: Regex::with_flags(r"[\p{L}\p{N}]", "u")?,
        opaque: [
            Regex::new(r"^__[A-Za-z0-9_-]+__$")?,
            Regex::with_flags(r"^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$", "i")?,
            Regex::new(r"^(?=.*[0-9])c[a-z0-9]{24}$")?,
            Regex::new(r"^(?=.*[0-9])[a-z][a-z0-9]{23}$")?,
        ],
        token: Regex::new(r"^(?=.*[a-z])(?=.*[A-Z])(?=.*[0-9])[A-Za-z0-9_-]{20,}$")?,
        words: [
            Regex::new(r"^[A-Za-z_-]+[0-9]+$")?,
            Regex::new(r"^[A-Za-z][a-z]*(?:[A-Z][a-z]+|[A-Z]{0,4}[0-9]|[_-][A-Za-z][a-z]+)*$")?,
        ],
    })
});

/// Whether a trimmed name says something to a person.
pub fn is_readable(name: &str) -> Result<bool, Failure> {
    let patterns = PATTERNS.as_ref();
    let patterns = patterns.map_err(|error| Failure::new(error.to_string()))?;
    let is = |pattern: &Regex| pattern.find(name).is_some();
    let opaque =
        patterns.opaque.iter().any(is) || is(&patterns.token) && !patterns.words.iter().any(is);
    Ok(is(&patterns.readable) && !opaque)
}

/// The name as a person is shown it, or `fallback` for one that says nothing.
pub fn shown_name<'a>(name: &'a str, fallback: &'a str) -> Result<&'a str, Failure> {
    let name = trim(name);
    Ok(if is_readable(name)? { name } else { fallback })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_no_name() {
        for name in [
            "Ann",
            "7",
            "日本",
            "Quarterly Q4 EMEA2026",
            "MarketingTeamBerlin2026",
        ] {
            assert!(is_readable(name).unwrap(), "{name}");
        }
        for name in [
            "",
            "!?",
            "__placeholder__",
            "0B0E7F8A-1111-2222-3333-444455556666",
            "cm4x1y2z3a4b5c6d7e8f9g0h1",
            "aB3dE5fG7hJ9kL1mN3pQ5r",
        ] {
            assert!(!is_readable(name).unwrap(), "{name}");
        }
    }
}
