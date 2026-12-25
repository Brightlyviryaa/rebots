//! The screen proxy's credential. Mirrors `packages/core/src/node/secrets-guard.ts`.

use std::fmt;

const DEV_SCREEN_PROXY_SECRET: &str = "dev-screen-proxy-secret-change-me-32chars";
const PLACEHOLDERS: [&str; 5] = [
    "dev-supervisor-token-change-me-32chars",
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

pub fn screen_proxy_secret(env: Env) -> Result<Secret, String> {
    let dev = dev_secret_allowed(env);
    let value = env("SCREEN_PROXY_SECRET")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if value.is_empty() {
        return if dev {
            Ok(Secret::new(DEV_SCREEN_PROXY_SECRET))
        } else {
            Err("Set SCREEN_PROXY_SECRET to a dedicated random screen proxy credential.".into())
        };
    }
    if !dev && PLACEHOLDERS.contains(&value.as_str()) {
        return Err(
            "Replace the SCREEN_PROXY_SECRET placeholder with a dedicated random credential."
                .into(),
        );
    }
    if ["BETTER_AUTH_SECRET", "SANDBOX_SUPERVISOR_TOKEN"]
        .iter()
        .any(|name| env(name).as_deref() == Some(value.as_str()))
    {
        return Err(
            "SCREEN_PROXY_SECRET must differ from BETTER_AUTH_SECRET and SANDBOX_SUPERVISOR_TOKEN."
                .into(),
        );
    }
    if !dev && value.encode_utf16().count() < 32 {
        return Err(
            "SCREEN_PROXY_SECRET must be at least 32 characters outside local tests.".into(),
        );
    }
    Ok(Secret::new(value))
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
}
