//! The chat apps in which people can write to their bots here, by the names that catalogs give
//! them. Mirrors `messagingPlatformsFromEnv` and `configuredMessaging` in `packages/adapters`, and
//! `isAvailableChatApp` in `packages/core/src/messaging/messaging-providers.ts`.

use std::collections::HashSet;

use rakazo_core::js::trim;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Each with its name and what it needs to be set up.
const PLATFORMS: [(&str, &str, &[&str]); 9] = [
    (
        "sendblue",
        "iMessage",
        &[
            "SENDBLUE_API_KEY_ID",
            "SENDBLUE_API_SECRET",
            "SENDBLUE_SIGNING_SECRET",
            "SENDBLUE_PHONE_NUMBER",
        ],
    ),
    (
        "linq",
        "iMessage",
        &["LINQ_API_KEY", "LINQ_SIGNING_SECRET", "LINQ_PHONE_NUMBER"],
    ),
    (
        "linq-whatsapp",
        "WhatsApp",
        &[
            "LINQ_WHATSAPP_API_KEY",
            "LINQ_WHATSAPP_SIGNING_SECRET",
            "LINQ_WHATSAPP_PHONE_NUMBER",
            "LINQ_WHATSAPP_ALLOWED_MARKETS",
        ],
    ),
    (
        "slack",
        "Slack",
        &["SLACK_BOT_TOKEN", "SLACK_SIGNING_SECRET"],
    ),
    (
        "whatsapp",
        "WhatsApp",
        &[
            "WHATSAPP_ACCESS_TOKEN",
            "WHATSAPP_PHONE_NUMBER_ID",
            "WHATSAPP_APP_SECRET",
            "WHATSAPP_VERIFY_TOKEN",
        ],
    ),
    (
        "telegram",
        "Telegram",
        &["TELEGRAM_BOT_TOKEN", "TELEGRAM_WEBHOOK_SECRET_TOKEN"],
    ),
    (
        "lark",
        "Feishu",
        &["LARK_APP_ID", "LARK_APP_SECRET", "LARK_VERIFICATION_TOKEN"],
    ),
    (
        "photon",
        "iMessage (Photon)",
        &["PHOTON_PROJECT_ID", "PHOTON_PROJECT_SECRET"],
    ),
    (
        "teams",
        "Microsoft Teams",
        &["TEAMS_APP_ID", "TEAMS_APP_PASSWORD", "TEAMS_APP_TENANT_ID"],
    ),
];
/// Those of which there can be more, each with a name of its own at the end of its settings.
const NAMED: [(&str, &str, [&str; 2]); 2] = [
    (
        "telegram",
        "Telegram",
        ["TELEGRAM_BOT_TOKEN_", "TELEGRAM_WEBHOOK_SECRET_TOKEN_"],
    ),
    (
        "photon",
        "iMessage",
        ["PHOTON_PROJECT_ID_", "PHOTON_PROJECT_SECRET_"],
    ),
];
/// What installing bots in Slack workspaces needs.
const INSTALLS: [&str; 3] = [
    "SLACK_CLIENT_ID",
    "SLACK_CLIENT_SECRET",
    "SLACK_SIGNING_SECRET",
];

#[derive(Clone, Default)]
pub struct ChatApps(HashSet<String>);

impl ChatApps {
    /// `variables` names all settings there are. `has_model` tells whether bots can answer those
    /// who sign up by writing to one.
    pub fn from_env(env: Env, variables: &[&str], has_model: bool) -> Self {
        let is_set = |name: &str| env(name).is_some_and(|value| !trim(&value).is_empty());
        let mut names = HashSet::new();
        let mut add = |id: &str, name: &str| {
            names.insert(id.to_owned());
            names.insert(name.to_lowercase());
        };
        let needs_model = env("MESSAGING_OPEN_SIGNUP").as_deref() == Some("true");
        if has_model || !needs_model {
            for (id, name, needed) in PLATFORMS {
                let is_replaced = id == "slack" && is_set("SLACK_CLIENT_ID");
                if !is_replaced && needed.iter().all(|name| is_set(name)) {
                    add(id, name);
                }
            }
            for (id, name, [first, second]) in NAMED {
                for of in variables.iter().filter_map(|name| name.strip_prefix(first)) {
                    let is_name = |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
                    let is_named = !of.is_empty() && of.bytes().all(is_name);
                    if is_named
                        && is_set(&format!("{first}{of}"))
                        && is_set(&format!("{second}{of}"))
                    {
                        let of = of.to_lowercase();
                        add(&format!("{id}-{of}"), &format!("{name} ({of})"));
                        let usual = PLATFORMS.iter().find(|(usual, ..)| *usual == id);
                        add(id, usual.map_or(id, |(_, name, _)| name));
                    }
                }
            }
        }
        if INSTALLS.iter().all(|name| is_set(name)) {
            add("slack", "Slack");
        }
        Self(names)
    }

    /// Whether one of an app's names is that of a chat app.
    pub fn holds<const N: usize>(&self, names: [&str; N]) -> bool {
        let mut names = names.into_iter();
        names.any(|name| self.0.contains(&trim(name).to_lowercase()))
    }
}
