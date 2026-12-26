//! Phone numbers of chat apps, and in which countries one that a model answers may write on
//! WhatsApp. Mirrors `linq-helpers.ts` and `linq-whatsapp-eligibility.ts` in
//! `packages/adapters/src/providers/messaging`.

use std::collections::BTreeSet;

use rakazo_core::js::{is_space, trim};

/// The European Economic Area.
const EEA: [&str; 30] = [
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IS", "IE", "IT",
    "LV", "LI", "LT", "LU", "MT", "NL", "NO", "PL", "PT", "RO", "SK", "SI", "ES", "SE",
];
/// Where WhatsApp lets assistants for any purpose write besides.
const OTHERS: [&str; 2] = ["BR", "TR"];

fn digits(text: &str) -> Option<String> {
    let is_mark = |letter: char| is_space(letter) || matches!(letter, '(' | ')' | '.' | '-');
    let digits: String = text.chars().filter(|letter| !is_mark(*letter)).collect();
    let is_number = digits.bytes().all(|byte| byte.is_ascii_digit())
        && !digits.starts_with('0')
        && (7..=15).contains(&digits.len());
    is_number.then_some(digits)
}

/// A number with its country's code, without what makes it easier to read.
pub fn number(text: &str) -> Option<String> {
    let digits = digits(trim(text).strip_prefix('+')?)?;
    Some(format!("+{digits}"))
}

/// The items of a list written in one text.
pub fn items(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter| is_space(letter) || letter == ',')
}

/// The countries by their codes, in their order.
pub fn markets<'a>(given: impl Iterator<Item = &'a str>) -> Result<Vec<String>, String> {
    let mut markets = BTreeSet::new();
    for market in given {
        let market = trim(market).to_uppercase();
        if market == "EEA" {
            markets.extend(EEA.map(str::to_owned));
        } else if EEA.contains(&market.as_str()) || OTHERS.contains(&market.as_str()) {
            markets.insert(market);
        } else if !market.is_empty() {
            return Err(format!(
                "WhatsApp market \"{market}\" is not eligible for general-purpose AI assistants (permitted: EEA, BR, TR)"
            ));
        }
    }
    if markets.is_empty() {
        let message = "At least one permitted WhatsApp market (EEA, BR, or TR) must be configured";
        return Err(message.into());
    }
    Ok(markets.into_iter().collect())
}

/// The numbers a line may write to where it is limited to some, in their order.
pub fn recipients<'a>(given: impl Iterator<Item = &'a str>) -> Result<Vec<String>, String> {
    let mut recipients = BTreeSet::new();
    for recipient in given.map(trim).filter(|given| !given.is_empty()) {
        let bare = recipient.strip_prefix('+').unwrap_or(recipient);
        let digits = digits(bare).ok_or_else(|| {
            format!("Invalid WhatsApp allowed recipient phone number: \"{recipient}\"")
        })?;
        recipients.insert(digits);
    }
    Ok(recipients.into_iter().collect())
}

/// Whether the text is a secret as Standard Webhooks write them.
pub fn is_webhook_secret(text: &str) -> bool {
    let text = trim(text);
    let text = text.strip_prefix("whsec_").unwrap_or(text);
    let bare = text.trim_end_matches('=');
    let is_known = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/');
    // Two of them hold the first byte.
    bare.bytes().all(is_known)
        && bare.len() >= 2
        && text.len() - bare.len() <= 2
        && text.len() % 4 != 1
}
