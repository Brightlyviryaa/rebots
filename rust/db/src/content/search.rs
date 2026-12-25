//! Blind index for search over encrypted content. Mirrors `encryption/content-crypto.ts`.
//!
//! Tokens are keyed HMACs of normalized words, word prefixes and Han pairs, truncated to 32 bits.
//! Equality and frequency within a Space are visible to a database reader. Collisions only cost a
//! false candidate, which callers filter after decryption.

use std::collections::{BTreeSet, HashSet};

use aws_lc_rs::hmac;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_script::{Script, UnicodeScript};

use super::crypto::DataKey;

const MAX_PREFIX: usize = 10;
const MIN_PREFIX: usize = 2;
/// The first distinct pairs of one message that count, which bounds hashing and index size.
const MAX_HAN_PAIRS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Word,
    Prefix,
    HanPair,
}

impl Domain {
    fn name(self) -> &'static [u8] {
        match self {
            Self::Word => b"word\0",
            Self::Prefix => b"prefix\0",
            Self::HanPair => b"han-pair\0",
        }
    }
}

/// The distinct words of a text, normalized, in the order they first appear.
pub fn terms(text: &str) -> Vec<String> {
    // The standard library knows newer characters, and would turn some of them into older letters.
    let known = |character: char| {
        if character.general_category() == GeneralCategory::Unassigned {
            ' '
        } else {
            character
        }
    };
    let normal: String = text.nfkc().map(known).collect::<String>().to_lowercase();
    let mut seen = HashSet::new();
    normal
        .split(|character: char| {
            !matches!(
                character.general_category_group(),
                GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
            )
        })
        .filter(|word| !word.is_empty() && seen.insert(*word))
        .map(str::to_owned)
        .collect()
}

fn token(key: &hmac::Key, domain: Domain, term: &[u8]) -> i32 {
    let mut context = hmac::Context::with_key(key);
    context.update(domain.name());
    context.update(term);
    let tag = context.sign();
    let first = tag.as_ref().first_chunk::<4>();
    i32::from_be_bytes(first.copied().unwrap_or_default())
}

/// The bytes `text.slice(0, units)` is hashed as. A character of two units cut in half leaves one
/// JavaScript writes as the replacement character.
fn prefix(term: &str, units: usize) -> Vec<u8> {
    let mut left = units;
    let mut bytes = Vec::with_capacity(units);
    for character in term.chars() {
        let size = character.len_utf16();
        if size > left {
            if left > 0 {
                bytes.extend_from_slice("\u{fffd}".as_bytes());
            }
            break;
        }
        left -= size;
        bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
    }
    bytes
}

fn han_pairs(terms: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut pairs = Vec::new();
    for term in terms {
        let mut previous: Option<(char, bool)> = None;
        for character in term.chars() {
            let han = character.script() == Script::Han;
            if let Some((before, was_han)) = previous
                && (was_han || han)
                && seen.insert((before, character))
            {
                pairs.push([before, character].iter().collect());
                if pairs.len() == MAX_HAN_PAIRS {
                    return pairs;
                }
            }
            previous = Some((character, han));
        }
    }
    pairs
}

/// The tokens of stored content: its words, and the prefixes a search box can match, with
/// adjacent pairs for chat messages.
pub fn index(key: &DataKey, words: &str, strings: &str, pairs: bool) -> Vec<i32> {
    let key = key.search();
    let mut tokens = BTreeSet::new();
    for term in terms(words) {
        tokens.insert(token(key, Domain::Word, term.as_bytes()));
    }
    let terms = terms(strings);
    for term in &terms {
        let length = term.encode_utf16().take(MAX_PREFIX).count();
        for units in MIN_PREFIX..=length {
            tokens.insert(token(key, Domain::Prefix, &prefix(term, units)));
        }
    }
    if pairs {
        for pair in han_pairs(&terms) {
            tokens.insert(token(key, Domain::HanPair, pair.as_bytes()));
        }
    }
    tokens.into_iter().collect()
}

/// Tokens every match must contain. Terms shorter than the shortest indexed prefix cannot be
/// looked up and give none.
pub fn query(key: &DataKey, query: &str, domain: Domain) -> Vec<i32> {
    let key = key.search();
    let terms = terms(query);
    match domain {
        Domain::Word => terms
            .iter()
            .map(|term| token(key, domain, term.as_bytes()))
            .collect(),
        Domain::HanPair => han_pairs(&terms)
            .iter()
            .map(|pair| token(key, domain, pair.as_bytes()))
            .collect(),
        Domain::Prefix => terms
            .iter()
            .filter(|term| term.encode_utf16().nth(MIN_PREFIX - 1).is_some())
            .map(|term| token(key, domain, &prefix(term, MAX_PREFIX)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn finds_what_typescript_indexed() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../generated/content-search.json")).unwrap();
        let key = DataKey::new("key".into(), "space".into(), 1, &[7; 32]).unwrap();
        for case in cases {
            let text = case["text"].as_str().unwrap();
            let own = json!({
                "text": text,
                "terms": terms(text),
                "index": index(&key, text, text, true),
                "word": query(&key, text, Domain::Word),
                "prefix": query(&key, text, Domain::Prefix),
                "hanPair": query(&key, text, Domain::HanPair),
            });
            assert_eq!(own, case);
        }
    }
}
