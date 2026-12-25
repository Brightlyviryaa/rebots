//! Removes secrets, addresses and content from everything logged. The patterns are the ones
//! `packages/logging/src/redaction.ts` runs, which explains each of them.

use std::sync::LazyLock;

use regress::{Match, Regex};
use serde_json::{Map, Value};

use crate::js;

const REDACTED: &str = "[Redacted]";
const USER: &str = "[user]";
const REDACTED_MARK: &str = "\u{fdd0}";
const USER_MARK: &str = "\u{fdd1}";
const STRAY_MARK: &str = "\u{fffd}";
const MAX_ROUNDS: usize = 8;
const REDACT_KEYS: [&str; 21] = [
    "email",
    "prompt",
    "message",
    "messages",
    "body",
    "content",
    "text",
    "blocks",
    "parts",
    "input",
    "output",
    "stdout",
    "stderr",
    "arguments",
    "transcript",
    "completion",
    "html",
    "markdown",
    "query",
    "rawheaders",
    "headers",
];
const SECRET_NAMES: [&str; 10] = [
    "password",
    "passwd",
    "secret",
    "token",
    "authorization",
    "cookie",
    "credential",
    "apikey",
    "api_key",
    "api-key",
];
const TOKEN_BUDGET_KEYS: [&str; 6] = [
    "configuredmaxtokens",
    "requestedmaxtokens",
    "effectivemaxtokens",
    "fixedtokens",
    "protectedtokens",
    "protectedtoolsteptokens",
];

struct Rules {
    written_marker: Regex,
    invalid_header_value: Regex,
    keyed_secret: Regex,
    bearer: Regex,
    url_credentials: Regex,
    page_share_link: Regex,
    email: Regex,
    emails: Regex,
    bare_secret: Regex,
    bare_secret_candidate: Regex,
    windows_profile_path: Regex,
    posix_profile_path: Regex,
}

impl Rules {
    fn load() -> Result<Self, String> {
        let patterns: Value =
            serde_json::from_str(include_str!("../../generated/redaction-patterns.json"))
                .map_err(|error| error.to_string())?;
        let regex = |name: &str| {
            let part = |field: &str| {
                patterns
                    .get(name)
                    .and_then(|pattern| pattern.get(field))
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("no {field} for {name}"))
            };
            Regex::with_flags(part("source")?, part("flags")?)
                .map_err(|error| format!("{name}: {error}"))
        };
        Ok(Self {
            written_marker: regex("WRITTEN_MARKER")?,
            invalid_header_value: regex("INVALID_HEADER_VALUE")?,
            keyed_secret: regex("KEYED_SECRET")?,
            bearer: regex("BEARER")?,
            url_credentials: regex("URL_CREDENTIALS")?,
            page_share_link: regex("PAGE_SHARE_LINK")?,
            email: regex("EMAIL")?,
            emails: regex("EMAILS")?,
            bare_secret: regex("BARE_SECRET")?,
            bare_secret_candidate: regex("BARE_SECRET_CANDIDATE")?,
            windows_profile_path: regex("WINDOWS_PROFILE_PATH")?,
            posix_profile_path: regex("POSIX_PROFILE_PATH")?,
        })
    }
}

static RULES: LazyLock<Result<Rules, String>> = LazyLock::new(Rules::load);

/// Compiles the patterns, so a service that could not redact does not start.
pub fn prepare() -> Result<(), String> {
    RULES.as_ref().map(|_| ()).map_err(Clone::clone)
}

/// `text` with every match rewritten, or nothing when there is none.
fn replace(
    regex: &Regex,
    text: &str,
    mut with: impl FnMut(&Match, &str, &mut String),
) -> Option<String> {
    let mut output = String::new();
    let mut copied = 0;
    let mut found = false;
    for matched in regex.find_iter(text) {
        found = true;
        output.push_str(text.get(copied..matched.start()).unwrap_or_default());
        with(&matched, text, &mut output);
        copied = matched.end();
    }
    if !found {
        return None;
    }
    output.push_str(text.get(copied..).unwrap_or_default());
    Some(output)
}

fn group<'t>(matched: &Match, text: &'t str, index: usize) -> &'t str {
    matched
        .group(index)
        .and_then(|range| text.get(range))
        .unwrap_or_default()
}

fn named<'t>(matched: &Match, text: &'t str, name: &str) -> &'t str {
    matched
        .named_group(name)
        .and_then(|range| text.get(range))
        .unwrap_or_default()
}

/// Most lines name no secret; they skip the rule that visits every word.
fn names_a_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("email") || SECRET_NAMES.iter().any(|name| lower.contains(name))
}

fn short_key(part: &str) -> bool {
    part.strip_prefix(['a', 'c', 's'])
        .and_then(|rest| rest.strip_prefix("k_"))
        .is_some_and(|key| !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

fn redact_bare_key(candidate: &str, output: &mut String) {
    let tail = candidate.get(3..).unwrap_or_default();
    let short_prefix = ["ak_", "ck_", "sk_"]
        .iter()
        .any(|prefix| candidate.starts_with(prefix));
    if !short_prefix
        || tail
            .bytes()
            .any(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        || !tail.contains(['_', '-'])
    {
        output.push_str(REDACTED_MARK);
        return;
    }
    for (index, part) in candidate.split('-').enumerate() {
        if index > 0 {
            output.push('-');
        }
        output.push_str(if short_key(part) { REDACTED_MARK } else { part });
    }
}

fn redact_candidate(rules: &Rules, candidate: &str, output: &mut String) {
    if !candidate.starts_with("eyJ") {
        redact_bare_key(candidate, output);
    } else if candidate.contains('.') {
        output.push_str(REDACTED_MARK);
    } else {
        let inner = replace(&rules.bare_secret, candidate, |matched, text, output| {
            redact_bare_key(matched.as_str(text), output);
        });
        output.push_str(inner.as_deref().unwrap_or(candidate));
    }
}

const RULE_COUNT: usize = 9;

/// One rule's rewrite of the text, or nothing when it finds nothing.
fn apply(rules: &Rules, rule: usize, text: &str) -> Option<String> {
    match rule {
        0 => replace(
            &rules.invalid_header_value,
            text,
            |matched, text, output| {
                let quote = group(matched, text, 1);
                for part in [
                    "Headers.append: ",
                    quote,
                    REDACTED_MARK,
                    quote,
                    " is an invalid header value.",
                ] {
                    output.push_str(part);
                }
            },
        ),
        1 if names_a_secret(text) => replace(&rules.keyed_secret, text, |matched, text, output| {
            let part = |name| named(matched, text, name);
            let (flag, bare) = (part("flag"), part("bareKey"));
            if !flag.is_empty() {
                output.push_str(flag);
                output.push_str(REDACTED_MARK);
            } else if !bare.is_empty() {
                output.push_str(bare);
                output.push('=');
                output.push_str(REDACTED_MARK);
            } else {
                let quote = part("quotedField");
                for part in [
                    part("key"),
                    part("keyQuote"),
                    part("separator"),
                    quote,
                    REDACTED_MARK,
                    quote,
                ] {
                    output.push_str(part);
                }
            }
        }),
        2 => replace(&rules.bearer, text, |_, _, output| {
            output.push_str("Bearer ");
            output.push_str(REDACTED_MARK);
        }),
        3 => replace(&rules.url_credentials, text, |matched, text, output| {
            output.push_str(group(matched, text, 1));
            output.push_str(REDACTED_MARK);
            output.push('@');
        }),
        4 => replace(&rules.page_share_link, text, |matched, text, output| {
            output.push_str(group(matched, text, 1));
            output.push_str(REDACTED_MARK);
        }),
        5 if text.contains('@') => replace(&rules.emails, text, |matched, text, output| {
            let addresses = rules.email.find_iter(matched.as_str(text)).count();
            output.push_str(&REDACTED_MARK.repeat(addresses.max(1)));
        }),
        6 => replace(
            &rules.bare_secret_candidate,
            text,
            |matched, text, output| redact_candidate(rules, matched.as_str(text), output),
        ),
        7 => replace(&rules.windows_profile_path, text, |_, _, output| {
            output.push_str(USER_MARK);
        }),
        8 => replace(&rules.posix_profile_path, text, |_, _, output| {
            output.push('/');
            output.push_str(USER_MARK);
        }),
        _ => None,
    }
}

pub fn redact_text(text: &str) -> String {
    // `prepare` refuses to start without the patterns; should they be missing all the same,
    // nothing is shown rather than everything.
    let Ok(rules) = RULES.as_ref() else {
        return REDACTED.into();
    };
    let marked = replace(&rules.written_marker, text, |matched, text, output| {
        output.push_str(match matched.as_str(text) {
            REDACTED => REDACTED_MARK,
            USER => USER_MARK,
            _ => STRAY_MARK,
        });
    });
    let mut redacted = marked.unwrap_or_else(|| text.to_owned());
    let mut settled = 0;
    for step in 0..RULE_COUNT * MAX_ROUNDS {
        if settled == RULE_COUNT {
            break;
        }
        match apply(rules, step % RULE_COUNT, &redacted) {
            Some(next) if next != redacted => {
                settled = 0;
                redacted = next;
            }
            _ => settled += 1,
        }
    }
    redacted
        .replace(REDACTED_MARK, REDACTED)
        .replace(USER_MARK, USER)
}

fn redacts_key(key: &str, value: &Value) -> bool {
    let normalized: String = key
        .to_lowercase()
        .chars()
        .filter(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || *character == '_'
        })
        .collect();
    let is_count = || {
        value
            .as_f64()
            .and_then(js::safe_integer)
            .is_some_and(|count| count >= 0)
    };
    if TOKEN_BUDGET_KEYS.contains(&normalized.replace('_', "").as_str()) && is_count() {
        return false;
    }
    REDACT_KEYS.contains(&normalized.as_str())
        || SECRET_NAMES.iter().any(|name| normalized.contains(name))
}

pub fn redact_map(map: Map<String, Value>) -> Map<String, Value> {
    map.into_iter()
        .map(|(key, value)| {
            let value = if redacts_key(&key, &value) {
                REDACTED.into()
            } else {
                redact_value(value)
            };
            (key, value)
        })
        .collect()
}

fn redact_value(value: Value) -> Value {
    match value {
        Value::String(text) => redact_text(&text).into(),
        Value::Array(items) => items.into_iter().map(redact_value).collect(),
        Value::Object(map) => Value::Object(redact_map(map)),
        plain => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn redacts_as_the_typescript_services_do() {
        let cases: Value =
            serde_json::from_str(include_str!("../../generated/redaction-cases.json")).unwrap();
        for case in cases["texts"].as_array().unwrap() {
            let (text, expected) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
            assert_eq!(redact_text(text), expected, "{text}");
        }
        let bindings = cases["bindings"][0].as_object().unwrap().clone();
        assert_eq!(Value::Object(redact_map(bindings)), cases["bindings"][1]);
    }

    #[test]
    fn reads_hostile_text_once() {
        let started = Instant::now();
        for part in [
            "a.",
            "eyJ-",
            "token ",
            "://a:",
            "\"token\\",
            "/p/",
            "x@",
            "é",
            "[{",
        ] {
            redact_text(&part.repeat(32 * 1024 / part.len()));
        }
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
