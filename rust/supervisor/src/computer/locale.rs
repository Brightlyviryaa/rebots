//! The owner's time zone and app language in a computer.

use std::collections::HashMap;
use std::sync::LazyLock;

use icu_locale::{Locale, LocaleCanonicalizer};
use rakazo_core::js::trim;
use regex::Regex;
use serde_json::Value;

use super::environment;

/// Time zones as Node spells them, by lowercase name. Zone files are case-sensitive.
static ZONES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../generated/time-zones.json")).unwrap_or_default()
});

/// The owner's clock and app language; each left out keeps the image's default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComputerLocale {
    pub timezone: Option<String>,
    pub language: Option<String>,
}

/// `Intl.getCanonicalLocales` for a plain language tag.
fn canonical_language(tag: &str) -> Option<String> {
    static TAG: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new("^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8}){0,2}$").ok());
    if !TAG.as_ref().is_some_and(|pattern| pattern.is_match(tag)) {
        return None;
    }
    let mut locale = Locale::try_from_str(tag).ok()?;
    LocaleCanonicalizer::new_extended().canonicalize(&mut locale);
    let name = locale.to_string();
    // Node writes this one old variant as an extension.
    Some(match name.strip_suffix("-posix") {
        Some(base) if locale.id.variants.len() == 1 => format!("{base}-u-va-posix"),
        _ => name,
    })
}

impl ComputerLocale {
    /// A value that is no IANA zone or language tag keeps the default instead of stopping the
    /// computer from starting.
    pub fn resolve(timezone: Option<&str>, language: Option<&str>) -> Self {
        let zone = trim(timezone.unwrap_or_default());
        let language = trim(language.unwrap_or_default()).replace('_', "-");
        Self {
            timezone: ZONES.get(&zone.to_ascii_lowercase()).cloned(),
            language: canonical_language(&language),
        }
    }

    /// `TZ` for the clock; `LANGUAGE` for the browser and the programs that read it.
    pub fn environment(&self) -> impl Iterator<Item = String> {
        let zone = self.timezone.iter().map(|zone| format!("TZ={zone}"));
        let language = self.language.iter().map(|tag| format!("LANGUAGE={tag}"));
        zone.chain(language)
    }

    /// Whether a computer runs with this locale; the environment is fixed when it is created.
    pub fn matches(&self, info: &Value) -> bool {
        let mut have: Vec<&str> = environment(info)
            .filter(|entry| entry.starts_with("TZ=") || entry.starts_with("LANGUAGE="))
            .collect();
        let mut want: Vec<String> = self.environment().collect();
        have.sort_unstable();
        want.sort_unstable();
        have == want
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_languages_as_node_does() {
        let cases: HashMap<String, Option<String>> =
            serde_json::from_str(include_str!("../../generated/languages.json")).unwrap();
        assert!(cases.len() > 40);
        for (tag, expected) in cases {
            let resolved = ComputerLocale::resolve(None, Some(&tag));
            assert_eq!(resolved.language, expected, "{tag}");
        }
    }

    #[test]
    fn names_time_zones_as_node_does() {
        let zone = |name| ComputerLocale::resolve(Some(name), None).timezone;
        assert_eq!(zone(" asia/kolkata ").as_deref(), Some("Asia/Calcutta"));
        assert_eq!(zone("Europe/Warsaw").as_deref(), Some("Europe/Warsaw"));
        assert_eq!(zone("Zulu").as_deref(), Some("UTC"));
        for unknown in ["Mars/Base", "+02:00", "", "localtime", "Factory"] {
            assert_eq!(zone(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn a_changed_locale_replaces_the_computer() {
        let locale = ComputerLocale::resolve(Some("Asia/Tokyo"), Some("ja"));
        let info = json!({ "Config": { "Env": ["LANGUAGE=ja", "A=b", "TZ=Asia/Tokyo"] } });
        assert!(locale.matches(&info));
        assert!(!ComputerLocale::default().matches(&info));
        assert!(ComputerLocale::default().matches(&json!({})));
    }
}
