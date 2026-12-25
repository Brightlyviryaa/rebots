//! Text shaped like a well-known credential. Mirrors `looksLikeCredential` in
//! `packages/core/src/agent-import/credentials.ts`.

use std::collections::HashSet;

use crate::patterns::Pattern;

/// Shapes other text has as well, so what they hold must also look random. Its first group is that.
static LOOSE: [Pattern; 2] = [
    Pattern::new(
        r"(?<![\w-])sk-(?:ant-(?:api\d\d-)?|or-v1-|proj-)?([A-Za-z0-9_-]{20,})",
        "",
    ),
    Pattern::new(r"\bbearer\s+([A-Za-z0-9._~+/-]{24,}=*)", "i"),
];
static CERTAIN: [Pattern; 11] = [
    Pattern::new(r"(?<![A-Za-z0-9])gh[pousr]_[A-Za-z0-9]{36,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])github_pat_[A-Za-z0-9_]{22,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])xox[abposr]-[A-Za-z0-9-]{10,}", ""),
    Pattern::new(
        r"(?<![A-Za-z0-9])(?:AKIA|ASIA)[0-9A-Z]{16}(?![A-Za-z0-9])",
        "",
    ),
    Pattern::new(
        r"(?<![A-Za-z0-9])AIza[0-9A-Za-z_-]{35}(?![0-9A-Za-z_-])",
        "",
    ),
    Pattern::new(r"(?<![A-Za-z0-9])glpat-[A-Za-z0-9_-]{20,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])hf_[A-Za-z0-9]{30,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])[rs]k_live_[A-Za-z0-9]{20,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])whsec_[A-Za-z0-9+/]{24,}", ""),
    Pattern::new(r"(?<![A-Za-z0-9])rk(?:z|pa)_[A-Za-z0-9_-]{20,}", ""),
    Pattern::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----", ""),
];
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

fn is_random(value: &str) -> bool {
    value.bytes().any(|byte| byte.is_ascii_alphabetic())
        && value.bytes().any(|byte| byte.is_ascii_digit())
        && value.chars().collect::<HashSet<_>>().len() > 4
}

pub fn looks_like_one(text: &str) -> bool {
    let random = |value: &str| is_random(value);
    CERTAIN.iter().any(|shape| shape.is_in(text))
        || LOOSE
            .iter()
            .any(|shape| shape.every(text, 1).iter().any(|value| random(value)))
        || HEADER.every(text, 1).iter().any(|token| {
            let value = VALUE.find(token).and_then(|found| found.group(1));
            value.is_some_and(|value| is_random(&value))
        })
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
