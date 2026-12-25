//! The credentials services share with each other. Mirrors
//! `packages/core/src/node/secrets-guard.ts`.

use std::fmt;

use subtle::ConstantTimeEq;

use crate::js::{length, trim};

const DEV_SUPERVISOR_TOKEN: &str = "dev-supervisor-token-change-me-32chars";
const DEV_SCREEN_PROXY_SECRET: &str = "dev-screen-proxy-secret-change-me-32chars";
const PLACEHOLDERS: [&str; 5] = [
    DEV_SUPERVISOR_TOKEN,
    DEV_SCREEN_PROXY_SECRET,
    "test-only-meeting-signing-key-change-before-production",
    "replace-with-32-plus-character-supervisor-token",
    "replace-with-32-plus-character-screen-proxy-secret",
];

/// A credential that cannot reach a log through `Debug`.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[Redacted]")
    }
}

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

fn dev_secret_allowed(env: Env) -> bool {
    env("RAKAZO_ALLOW_DEV_SECRETS").as_deref() == Some("1")
        || matches!(env("VITEST").as_deref(), Some("true" | "1"))
        || matches!(env("NODE_ENV").as_deref(), Some("development" | "test"))
}

const DEV_ENCRYPTION_KEY: &str = "dev-encryption-key";
const DEV_AUTH_SECRET: &str = "dev-secret-change-me-please-32chars";

/// A secret that is used as written, spaces included.
fn runtime_secret(env: Env, name: &str, development: &str) -> Result<Secret, String> {
    let value = env(name).unwrap_or_default();
    match trim(&value) {
        "" if dev_secret_allowed(env) => Ok(Secret::new(development)),
        known if (known.is_empty() || known == development) && !dev_secret_allowed(env) => Err("Set BETTER_AUTH_SECRET and ENCRYPTION_KEY to long random strings before starting Rakazo outside local development or tests.".into()),
        _ => Ok(Secret::new(value)),
    }
}

/// The key stored credentials are encrypted with.
pub fn encryption_key(env: Env) -> Result<Secret, String> {
    runtime_secret(env, "ENCRYPTION_KEY", DEV_ENCRYPTION_KEY)
}

/// The key sessions are signed with.
pub fn auth_secret(env: Env) -> Result<Secret, String> {
    runtime_secret(env, "BETTER_AUTH_SECRET", DEV_AUTH_SECRET)
}

/// Whether new content is encrypted at rest. Existing ciphertext is decrypted either way, so
/// switching off never strands data. Unset, it is on, except in local development.
pub fn content_encryption(env: Env) -> Result<bool, String> {
    let value = env("CONTENT_ENCRYPTION").unwrap_or_default();
    match trim(&value).to_lowercase().as_str() {
        "on" => Ok(true),
        "off" => Ok(false),
        "" => Ok(env("NODE_ENV").as_deref() != Some("development")
            && env("RAKAZO_ALLOW_DEV_SECRETS").as_deref() != Some("1")),
        _ => Err("CONTENT_ENCRYPTION must be \"on\" or \"off\".".into()),
    }
}

struct Dedicated {
    name: &'static str,
    /// Credentials it must not be a copy of: a leak at one boundary must not open another.
    conflicts: &'static [&'static str],
    missing: &'static str,
    conflict: &'static str,
    development: Option<&'static str>,
}

fn dedicated(env: Env, wanted: &Dedicated) -> Result<Secret, String> {
    let Dedicated { name, .. } = wanted;
    let dev = dev_secret_allowed(env);
    let value = env(name)
        .map(|value| trim(&value).to_owned())
        .unwrap_or_default();
    if value.is_empty() {
        return match wanted.development.filter(|_| dev) {
            Some(fallback) => Ok(Secret::new(fallback)),
            None => Err(wanted.missing.into()),
        };
    }
    if !dev && PLACEHOLDERS.contains(&value.as_str()) {
        return Err(format!(
            "Replace the {name} placeholder with a dedicated random credential."
        ));
    }
    if wanted
        .conflicts
        .iter()
        .any(|other| env(other).as_deref() == Some(value.as_str()))
    {
        return Err(wanted.conflict.into());
    }
    if !dev && length(&value) < 32 {
        return Err(format!(
            "{name} must be at least 32 characters outside local tests."
        ));
    }
    Ok(Secret::new(value))
}

pub fn screen_proxy_secret(env: Env) -> Result<Secret, String> {
    dedicated(
        env,
        &Dedicated {
            name: "SCREEN_PROXY_SECRET",
            conflicts: &["BETTER_AUTH_SECRET", "SANDBOX_SUPERVISOR_TOKEN"],
            missing: "Set SCREEN_PROXY_SECRET to a dedicated random screen proxy credential.",
            conflict: "SCREEN_PROXY_SECRET must differ from BETTER_AUTH_SECRET and SANDBOX_SUPERVISOR_TOKEN.",
            development: Some(DEV_SCREEN_PROXY_SECRET),
        },
    )
}

pub fn supervisor_token(env: Env) -> Result<Secret, String> {
    dedicated(
        env,
        &Dedicated {
            name: "SANDBOX_SUPERVISOR_TOKEN",
            conflicts: &["BETTER_AUTH_SECRET", "SCREEN_PROXY_SECRET"],
            missing: "Set SANDBOX_SUPERVISOR_TOKEN to a dedicated random supervisor credential.",
            conflict: "SANDBOX_SUPERVISOR_TOKEN must differ from BETTER_AUTH_SECRET and SCREEN_PROXY_SECRET.",
            development: Some(DEV_SUPERVISOR_TOKEN),
        },
    )
}

pub fn updater_token(env: Env) -> Result<Secret, String> {
    dedicated(
        env,
        &Dedicated {
            name: "RAKAZO_UPDATER_TOKEN",
            conflicts: &[
                "BETTER_AUTH_SECRET",
                "SANDBOX_SUPERVISOR_TOKEN",
                "SCREEN_PROXY_SECRET",
            ],
            missing: "Set RAKAZO_UPDATER_TOKEN to a dedicated random updater credential.",
            conflict: "RAKAZO_UPDATER_TOKEN must differ from BETTER_AUTH_SECRET, SANDBOX_SUPERVISOR_TOKEN, and SCREEN_PROXY_SECRET.",
            development: None,
        },
    )
}

/// Whether an `Authorization` header carries this bearer token, compared in constant time.
pub fn bearer_matches(authorization: Option<&[u8]>, token: &Secret) -> bool {
    let supplied = authorization
        .and_then(|header| header.split_at_checked(7))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case(b"bearer "));
    supplied.is_some_and(|(_, supplied)| supplied.ct_eq(token.reveal().as_bytes()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(pairs: &[(&str, &str)]) -> Result<String, String> {
        screen_proxy_secret(&|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
        .map(|secret| secret.reveal().to_owned())
    }

    #[test]
    fn requires_a_dedicated_strong_secret_outside_development() {
        let strong = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            resolve(&[("SCREEN_PROXY_SECRET", strong)]).as_deref(),
            Ok(strong)
        );
        assert!(resolve(&[]).is_err());
        assert!(resolve(&[("SCREEN_PROXY_SECRET", "short")]).is_err());
        assert!(resolve(&[("SCREEN_PROXY_SECRET", DEV_SCREEN_PROXY_SECRET)]).is_err());
        assert!(
            resolve(&[
                ("SCREEN_PROXY_SECRET", strong),
                ("BETTER_AUTH_SECRET", strong)
            ])
            .is_err()
        );
        assert_eq!(
            resolve(&[("NODE_ENV", "test")]).as_deref(),
            Ok(DEV_SCREEN_PROXY_SECRET)
        );
    }

    #[test]
    fn takes_only_the_whole_token() {
        let token = Secret::new("fixture-token");
        assert!(bearer_matches(Some(b"bEaReR fixture-token"), &token));
        for wrong in [
            &b"Bearer fixture-toke"[..],
            b"fixture-token",
            b"",
            b"Basic fixture-token",
        ] {
            assert!(!bearer_matches(Some(wrong), &token));
        }
        assert!(!bearer_matches(None, &token));
    }
}
