//! The email domains new members may come from. Mirrors
//! `packages/core/src/account/organization-domains.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;

use crate::rpc::error::Error;

/// How many domains one organization lists.
pub const MAX: usize = 20;
/// Short enough that an address on it fits an invitation and is audited whole.
const MAX_LENGTH: usize = 200;
/// Accounts made by sending a message have an address here, which nobody owns.
const MESSAGING: &str = "messaging.invalid";

fn is_label(label: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let ends = label.bytes().next().is_some_and(plain) && label.bytes().last().is_some_and(plain);
    ends && label.len() <= 63 && label.bytes().all(|byte| plain(byte) || byte == b'-')
}

/// A domain as it is stored: in lower case and without one leading "@". Nothing for anything but a
/// host name with a dot.
pub fn normalized(given: &str) -> Option<String> {
    let given = trim(given).to_lowercase();
    let domain = given.strip_prefix('@').unwrap_or(&given);
    let valid =
        domain.len() <= MAX_LENGTH && domain.contains('.') && domain.split('.').all(is_label);
    (valid && domain != MESSAGING).then(|| domain.to_owned())
}

/// Whether an address may join: any when no domain is listed, else one whose whole domain is, so a
/// subdomain or a look-alike never matches.
pub fn allow(domains: &[String], email: &str) -> bool {
    if domains.is_empty() {
        return true;
    }
    let email = trim(email).to_lowercase();
    match email.split_once('@') {
        Some((name, domain)) => !name.is_empty() && domains.iter().any(|allowed| allowed == domain),
        None => false,
    }
}

fn not_allowed(message: &str) -> Error {
    let refused = ClientError::new(Kind::Forbidden, message);
    refused.with_code("EMAIL_DOMAIN_NOT_ALLOWED").into()
}

/// Only the organization's managers learn that it limits its domains.
pub fn not_invitable() -> Error {
    not_allowed("Only email addresses on this organization's allowed domains can be invited")
}

pub fn not_joinable() -> Error {
    not_allowed("Your email domain is not allowed to join this organization")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_host_name_is_a_domain() {
        assert_eq!(normalized(" @Example.COM "), Some("example.com".into()));
        for wrong in [
            "",
            "example",
            "@@example.com",
            "*.example.com",
            "-a.example",
            "a-.example",
            "a..b",
            "https://example.com",
            "example.com/x",
            "messaging.invalid",
            "exämple.com",
        ] {
            assert_eq!(normalized(wrong), None, "{wrong}");
        }
        assert!(normalized(&format!("{}.example", "a".repeat(63))).is_some());
        assert!(normalized(&format!("{}.example", "a".repeat(64))).is_none());
        assert!(normalized(&vec!["a".repeat(50); 4].join(".")).is_none());
    }

    #[test]
    fn a_look_alike_never_joins() {
        let allowed = ["example.com".to_owned()];
        assert!(allow(&[], "anyone"));
        assert!(allow(&allowed, " Ann@Example.com"));
        for wrong in [
            "a@sub.example.com",
            "a@example.com@evil.example",
            "@example.com",
            "example.com",
        ] {
            assert!(!allow(&allowed, wrong), "{wrong}");
        }
    }
}
