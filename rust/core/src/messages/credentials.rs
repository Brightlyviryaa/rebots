//! Text shaped like a well-known credential. Mirrors `looksLikeCredential` in
//! `packages/core/src/agent-import/credentials.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::patterns::Pattern;

/// Whole workspaces are searched, so nearly all of it is a scan that takes one pass.
struct Shapes {
    /// Nothing else looks like these.
    certain: Regex,
    /// Other text has these shapes as well, so what the group holds must also look random.
    loose: [Regex; 2],
    header: Regex,
}

static SHAPES: LazyLock<Option<Shapes>> = LazyLock::new(|| {
    let certain = [
        "gh[pousr]_[A-Za-z0-9]{36}",
        "github_pat_[A-Za-z0-9_]{22}",
        "xox[abposr]-[A-Za-z0-9-]{10}",
        "(?:AKIA|ASIA)[0-9A-Z]{16}(?:[^A-Za-z0-9]|$)",
        "AIza[0-9A-Za-z_-]{35}(?:[^0-9A-Za-z_-]|$)",
        "glpat-[A-Za-z0-9_-]{20}",
        "hf_[A-Za-z0-9]{30}",
        "[rs]k_live_[A-Za-z0-9]{20}",
        "whsec_[A-Za-z0-9+/]{24}",
        "rk(?:z|pa)_[A-Za-z0-9_-]{20}",
    ];
    let certain = format!(
        "(?:^|[^A-Za-z0-9])(?:{})|-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
        certain.join("|")
    );
    let loose = [
        "(?:^|[^A-Za-z0-9_-])sk-(?:ant-(?:api[0-9][0-9]-)?|or-v1-|proj-)?([A-Za-z0-9_-]{20,})",
        // JavaScript's spaces.
        r"(?i-u:\bbearer)[[\s--\x{85}]\x{feff}]+([A-Za-z0-9._~+/-]{24,}=*)",
    ];
    Some(Shapes {
        certain: Regex::new(&certain).ok()?,
        loose: [Regex::new(loose[0]).ok()?, Regex::new(loose[1]).ok()?],
        header: Regex::new("(?i-u:api[-_]?key)").ok()?,
    })
});
/// The value stays to be looked at as a header of its own where it starts a line. The first colon
/// belongs to it, so that the scheme of an address is no value.
static HEADER: Pattern = Pattern::new(
    r#"(?:\b|_)api[-_]?key["'`]?[ \t]*:[ \t]*(?:\r?\n[ \t]*)?["'`]?(?=([^\s"'`,:;)\]}]+:?))"#,
    "i",
);
static VALUE: Pattern = Pattern::new(
    r"^([A-Za-z0-9_+/-][A-Za-z0-9._+/-]{22,}[A-Za-z0-9_+/-])=*[.!?]*$",
    "",
);

/// A word that is one long token without a known start, such as the key that a bot's webhook gets.
static BARE: Pattern = Pattern::new(
    r"(?<![\w+/.-])(?=[\w-]*[a-z])(?=[\w-]*[A-Z])(?=[\w-]*\d)([A-Za-z0-9_-]{32,})(?![\w+.=-])",
    "",
);

fn is_random(value: &str) -> bool {
    value.bytes().any(|byte| byte.is_ascii_alphabetic())
        && value.bytes().any(|byte| byte.is_ascii_digit())
        && value.chars().collect::<HashSet<_>>().len() > 4
}

pub fn looks_like_one(text: &str) -> bool {
    let Some(shapes) = SHAPES.as_ref() else {
        return true;
    };
    let is_loose = |shape: &Regex| {
        let mut found = shape.captures_iter(text).filter_map(|found| found.get(1));
        found.any(|value| is_random(value.as_str()))
    };
    let is_header = || {
        HEADER.every(text, 1).iter().any(|token| {
            let value = VALUE.find(token).and_then(|found| found.group(1));
            value.is_some_and(|value| is_random(&value))
        })
    };
    shapes.certain.is_match(text)
        || shapes.loose.iter().any(is_loose)
        || (shapes.header.is_match(text) && is_header())
}

/// Whether a word is a random token. Stricter than `looks_like_one`, for text that is about to be
/// published.
pub fn has_random_token(text: &str) -> bool {
    BARE.every(text, 1).into_iter().any(is_random)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placeholder_is_no_credential() {
        let random = "Ab3dEf6hIj9kLm2nOp5qRs8t";
        assert!(looks_like_one(&format!("use sk-proj-{random} now")));
        assert!(looks_like_one(&format!("API_KEY: \"{random}\"")));
        assert!(looks_like_one("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(!looks_like_one("sk-xxxxxxxxxxxxxxxxxxxxxxxxxxxx"));
        assert!(!looks_like_one(
            "api key: https://example.com/abcdefghijkl123456"
        ));
    }
}
