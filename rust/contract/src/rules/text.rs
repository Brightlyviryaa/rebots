//! Rules about one piece of text.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use rakazo_core::{js, zones};
use regress::Regex;
use url::Url;

use super::{Found, Scope, trimmed};
use crate::check;
use crate::value::Value;

/// The patterns of the rules, each read once.
static PATTERNS: LazyLock<RwLock<HashMap<String, Arc<Regex>>>> = LazyLock::new(RwLock::default);

/// Whether text matches a pattern written as `flags/source`, or just as its source.
fn matches_flags(source: &str, flags: &str, text: &str) -> bool {
    let name = format!("{flags}/{source}");
    let known = PATTERNS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&name)
        .cloned();
    let pattern = match known {
        Some(pattern) => pattern,
        None => {
            // Sources are the contract's own, so a pattern that cannot be read is caught in tests.
            let Ok(pattern) = Regex::with_flags(source, flags) else {
                return false;
            };
            let pattern = Arc::new(pattern);
            let mut patterns = PATTERNS.write().unwrap_or_else(PoisonError::into_inner);
            patterns.insert(name, pattern.clone());
            pattern
        }
    };
    check::matches(&pattern, text)
}

pub(super) fn matches(source: &str, text: &str) -> bool {
    matches_flags(source, "", text)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn bytes(value: &Value) -> f64 {
    text(value).len() as f64
}

pub(super) fn one_line(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let gap = |character: char| character.is_control() || js::is_space(character);
    let words = text(value).split(gap).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ").into()
}

pub(super) fn without_separators(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let kept = |character: &char| *character != '-' && !js::is_space(*character);
    text(value).chars().filter(kept).collect::<String>().into()
}

pub(super) fn lowercase_domain(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let address = text(value);
    match address.rsplit_once('@') {
        Some((name, domain)) => format!("{name}@{}", domain.to_lowercase()).into(),
        None => address.into(),
    }
}

/// A header a person may set, which leaves out what the connection itself needs.
pub(super) fn settable_header(value: &Value, _: &Scope) -> bool {
    const RESERVED: &str = "^(host|connection|content-length|content-type|transfer-encoding|te|trailer|upgrade|cookie|origin|referer|accept|proxy-.*|sec-.*|.*forwarded.*)$";
    !matches_flags(RESERVED, "i", text(value))
}

pub(super) fn model_header(value: &Value, scope: &Scope) -> bool {
    let name = trimmed(value).to_lowercase();
    !scope
        .list("RESERVED_HEADERS")
        .any(|reserved| reserved == name)
        && !name.starts_with("proxy-")
        && !name.starts_with("sec-")
}

/// A name no address of the service itself uses.
pub(super) fn free_email_name(value: &Value, scope: &Scope) -> bool {
    let name = text(value);
    let taken = |reserved: &str| {
        name.strip_prefix(reserved)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-', '_']))
    };
    !name.starts_with("rakazo") && !scope.list("RESERVED_BOT_EMAIL_NAMES").any(taken)
}

pub(super) fn time_zone(value: &Value, _: &Scope) -> bool {
    zones::find(text(value)).is_some()
}

/// Twelve to nineteen digits with a right Luhn sum.
pub(super) fn card_number(value: &Value, _: &Scope) -> bool {
    let digits = text(value).as_bytes();
    if !(12..=19).contains(&digits.len()) || !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(index, digit)| match u32::from(digit - b'0') {
            digit if index % 2 == 0 => digit,
            digit if digit > 4 => digit * 2 - 9,
            digit => digit * 2,
        })
        .sum();
    sum.is_multiple_of(10)
}

pub(super) fn plain_content(value: &Value, _: &Scope) -> bool {
    !text(value)
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\t' | '\n' | '\r'))
}

pub(super) fn printable_path(value: &Value, _: &Scope) -> bool {
    !matches_flags(r"[\p{Cc}\p{Cf}]", "u", text(value))
}

/// Names every JavaScript object already has.
const INHERITED: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

pub(super) fn skill_file_path(value: &Value, _: &Scope) -> bool {
    let path = text(value);
    let odd = |character: char| character.is_control() || r"\:%?#".contains(character);
    !path.contains(odd)
        && !INHERITED.contains(&path)
        && path.to_lowercase() != "skill.md"
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | "..") && segment == js::trim(segment))
}

pub(super) fn import_path(value: &Value, scope: &Scope) -> bool {
    let path = text(value);
    if scope.list("EXPORT_PATHS").any(|export| export == path) {
        return true;
    }
    if !path.to_lowercase().ends_with(".md") && !scope.matches("AGENT_IMPORT_CONFIG_PATH", path) {
        return false;
    }
    let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    !drive
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

pub(super) fn avatar(value: &Value, scope: &Scope) -> bool {
    let avatar = text(value);
    #[allow(clippy::cast_precision_loss)]
    let length = js::length(avatar) as f64;
    if avatar.is_empty() || length > scope.number("BOT_AVATAR_VALUE_MAX_LENGTH") {
        return false;
    }
    ["HEX_COLOR", "SHAPE_SUFFIX", "DATA_IMAGE"]
        .iter()
        .any(|pattern| scope.matches(pattern, avatar))
        || is_wardrobe(avatar, scope)
}

/// A color with a prop, a hat and an outfit.
fn is_wardrobe(avatar: &str, scope: &Scope) -> bool {
    let Some((color, worn)) = avatar.split_once("::wear_") else {
        return false;
    };
    let mut parts = worn.split('.');
    scope.matches("HEX_COLOR", color)
        && ["AVATAR_PROPS", "AVATAR_HATS", "BIRD_OUTFITS"]
            .iter()
            .all(|list| {
                parts
                    .next()
                    .is_some_and(|part| scope.list(list).any(|one| one == part))
            })
        && parts.next().is_none()
}

/// The secret of an authenticator key as people paste it, from a link whose settings authenticator
/// apps know or typed with spaces and dashes.
fn pasted_key(text: &str) -> Option<Cow<'_, str>> {
    let link = js::trim(text);
    if js::length(link) > 1024 {
        return None;
    }
    if !link
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("otpauth:"))
    {
        return Some(text.into());
    }
    let url = Url::parse(link).ok()?;
    if url.port().is_some() || !url.host_str()?.eq_ignore_ascii_case("totp") {
        return None;
    }
    let setting = |name: &str| {
        let mut settings = url.query_pairs();
        let found = settings.find(|(setting, _)| setting.to_lowercase() == name);
        found.map(|(_, value)| value.into_owned())
    };
    let hash = setting("algorithm").map(|hash| hash.to_lowercase());
    let known = |setting: Option<String>, allowed: [f64; 2]| {
        setting.is_none_or(|value| {
            js::finite_number(&value).is_some_and(|value| allowed.contains(&value))
        })
    };
    let fits = matches!(hash.as_deref(), None | Some("sha1" | "sha256" | "sha512"))
        && known(setting("digits"), [6.0, 8.0])
        && known(setting("period"), [30.0, 60.0]);
    fits.then(|| setting("secret").unwrap_or_default().into())
}

/// Whether text is empty or an authenticator key: a base32 secret of whole bytes. Mirrors
/// `authenticatorKey` in `packages/contracts/src/bots/bot-secrets.ts`.
pub(super) fn is_authenticator_key_or_none(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let Some(key) = pasted_key(text) else {
        return false;
    };
    let kept = key.chars().filter(|one| *one != '-' && !js::is_space(*one));
    let key = kept.collect::<String>().to_uppercase();
    let secret = key.trim_end_matches('=');
    let padding = key.len() - secret.len();
    let rest = secret.len() % 8;
    !matches!(rest, 1 | 3 | 6)
        && (padding == 0 || padding == (8 - rest) % 8)
        && (16..=256).contains(&secret.len())
        && secret
            .bytes()
            .all(|one| matches!(one, b'A'..=b'Z' | b'2'..=b'7'))
}
