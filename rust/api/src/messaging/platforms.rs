//! The chat apps that the environment connects, and what each is called. Mirrors
//! `packages/adapters/src/messaging/messaging-platforms.ts` and `messagingProviderName` in
//! `packages/core/src/messaging/messaging-providers.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use rakazo_core::js::{compare, trim};
use rakazo_core::logging::Logger;
use url::Url;

use super::phones;
use super::telegram::Telegram;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Where people write to the bots in a chat app.
pub enum Address {
    Unknown,
    Known(String),
    /// Telegram says what its bot is called.
    Asked(Arc<Telegram>),
}

pub struct Platform {
    pub provider: String,
    pub address: Address,
}

impl Platform {
    fn new(provider: &str, address: Address) -> Self {
        Self {
            provider: provider.into(),
            address,
        }
    }
}

/// Each with what it needs to be set up, in the order in which they are listed.
const NEEDED: [(&str, &[&str]); 9] = [
    (
        "sendblue",
        &[
            "SENDBLUE_API_KEY_ID",
            "SENDBLUE_API_SECRET",
            "SENDBLUE_SIGNING_SECRET",
            "SENDBLUE_PHONE_NUMBER",
        ],
    ),
    ("slack", &["SLACK_BOT_TOKEN", "SLACK_SIGNING_SECRET"]),
    (
        "teams",
        &["TEAMS_APP_ID", "TEAMS_APP_PASSWORD", "TEAMS_APP_TENANT_ID"],
    ),
    (
        "whatsapp",
        &[
            "WHATSAPP_ACCESS_TOKEN",
            "WHATSAPP_PHONE_NUMBER_ID",
            "WHATSAPP_APP_SECRET",
            "WHATSAPP_VERIFY_TOKEN",
        ],
    ),
    (
        "telegram",
        &["TELEGRAM_BOT_TOKEN", "TELEGRAM_WEBHOOK_SECRET_TOKEN"],
    ),
    (
        "lark",
        &["LARK_APP_ID", "LARK_APP_SECRET", "LARK_VERIFICATION_TOKEN"],
    ),
    (
        "linq",
        &["LINQ_API_KEY", "LINQ_SIGNING_SECRET", "LINQ_PHONE_NUMBER"],
    ),
    (
        "linq-whatsapp",
        &[
            "LINQ_WHATSAPP_API_KEY",
            "LINQ_WHATSAPP_SIGNING_SECRET",
            "LINQ_WHATSAPP_PHONE_NUMBER",
            "LINQ_WHATSAPP_ALLOWED_MARKETS",
        ],
    ),
    ("photon", &["PHOTON_PROJECT_ID", "PHOTON_PROJECT_SECRET"]),
];

pub fn name(provider: &str) -> String {
    let own = |start| {
        let own = provider.strip_prefix(start);
        own.filter(|own| !own.is_empty())
    };
    if let Some(bot) = own("telegram-") {
        return format!("Telegram ({bot})");
    }
    if let Some(project) = own("photon-") {
        return format!("iMessage ({project})");
    }
    let name = match provider {
        "sendblue" | "linq" => "iMessage",
        "linq-whatsapp" | "whatsapp" => "WhatsApp",
        "slack" => "Slack",
        "telegram" => "Telegram",
        "lark" => "Feishu",
        "photon" => "iMessage (Photon)",
        "teams" => "Microsoft Teams",
        other => other,
    };
    name.into()
}

struct Reading<'a> {
    env: Env<'a>,
    variables: &'a [&'a str],
    log: &'a Logger,
}

impl Reading<'_> {
    fn value(&self, name: &str) -> Option<String> {
        let value = (self.env)(name)?;
        let value = trim(&value);
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn number(&self, name: &str) -> Result<Address, String> {
        let number = self.value(name).and_then(|given| phones::number(&given));
        let number = number.ok_or_else(|| format!("{name} must be a valid E.164 phone number"))?;
        Ok(Address::Known(number))
    }

    fn telegram(&self, token: &str) -> Address {
        let place = (self.env)("TELEGRAM_API_BASE_URL");
        Address::Asked(Telegram::new(place, token).into())
    }

    fn is_switch(&self, name: &str) -> Result<(), String> {
        let value = self.value(name).map(|value| value.to_lowercase());
        match value.as_deref() {
            None | Some("on" | "true" | "1" | "off" | "false" | "0") => Ok(()),
            _ => Err(format!("{name} must be on or off")),
        }
    }

    fn is_place(&self, name: &str, of: &str) -> Result<(), String> {
        let Some(place) = self.value(name) else {
            return Ok(());
        };
        match Url::parse(&place) {
            Err(_) => Err(format!("{of} must be a valid https:// URL")),
            Ok(url) if url.scheme() != "https" => Err(format!("{of} must use https://")),
            Ok(_) => Ok(()),
        }
    }

    /// Whether the rest of an app's settings are such that it can work.
    fn check(&self, provider: &str) -> Result<(), String> {
        match provider {
            "telegram" => {
                self.is_switch("TELEGRAM_GROUPS")?;
                self.is_switch("TELEGRAM_BUSINESS_MODE")
            }
            "lark" => {
                let domain = self.value("LARK_DOMAIN");
                let domain = domain.map(|domain| domain.to_lowercase());
                match domain.as_deref() {
                    None | Some("feishu" | "lark") => Ok(()),
                    _ => Err("LARK_DOMAIN must be feishu or lark".into()),
                }
            }
            "linq" => self.is_place("LINQ_API_URL", "Linq baseUrl"),
            "linq-whatsapp" => {
                let markets = self.value("LINQ_WHATSAPP_ALLOWED_MARKETS");
                phones::markets(phones::items(&markets.unwrap_or_default()))?;
                if let Some(given) = self.value("LINQ_WHATSAPP_ALLOWED_RECIPIENTS") {
                    phones::recipients(phones::items(&given))?;
                }
                self.is_place("LINQ_WHATSAPP_API_URL", "Linq WhatsApp baseUrl")?;
                let secrets = [
                    "LINQ_WHATSAPP_SIGNING_SECRET",
                    "LINQ_WHATSAPP_PREVIOUS_SIGNING_SECRET",
                ];
                let mut secrets = secrets.iter().filter_map(|name| self.value(name));
                if !secrets.all(|secret| phones::is_webhook_secret(&secret)) {
                    let message = "Linq WhatsApp signing secrets must be valid Standard Webhooks base64 secrets";
                    return Err(message.into());
                }
                Ok(())
            }
            "whatsapp" => {
                let Some(place) = self.value("WHATSAPP_API_URL") else {
                    return Ok(());
                };
                let url = Url::parse(&place).ok().filter(|url| {
                    let has_account = !url.username().is_empty()
                        || url.password().is_some_and(|word| !word.is_empty());
                    url.scheme() == "https" && !has_account && !place.contains(['?', '#'])
                });
                let message = "WHATSAPP_API_URL must be an HTTPS URL without credentials, a query or a fragment.";
                url.map(|_| ()).ok_or_else(|| message.into())
            }
            _ => Ok(()),
        }
    }

    /// Those with a name of their own at the end of their settings, by that name: what tells them
    /// apart, which none may share with another, and nothing where the rest is missing.
    fn named(&self, first: &str, second: &str) -> Vec<(String, String)> {
        let is_name = |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
        let names = self.variables.iter().filter_map(|variable| {
            let name = variable.strip_prefix(first)?;
            (!name.is_empty() && name.bytes().all(is_name)).then_some(name)
        });
        let mut named: Vec<_> = names
            .filter_map(|name| {
                let value = self.value(&format!("{first}{name}"))?;
                self.value(&format!("{second}{name}"))?;
                Some((name.to_lowercase(), value))
            })
            .collect();
        named.sort_by(|(one, _), (two, _)| compare(one, two));
        named
    }

    fn add_named(&self, platforms: &mut Vec<Platform>, of: &str) -> Result<(), String> {
        let (settings, skipped) = match of {
            "telegram" => (
                ["TELEGRAM_BOT_TOKEN", "TELEGRAM_WEBHOOK_SECRET_TOKEN"],
                "skipping Telegram bot that reuses another bot's token",
            ),
            "photon" => (
                ["PHOTON_PROJECT_ID", "PHOTON_PROJECT_SECRET"],
                "skipping Photon project that reuses another provider's project",
            ),
            _ => return Ok(()),
        };
        let [first, second] = settings;
        let is_mounted = platforms.iter().any(|platform| platform.provider == of);
        let usual = is_mounted.then(|| self.value(first)).flatten();
        let mut used: HashSet<String> = usual.into_iter().collect();
        for (name, value) in self.named(&format!("{first}_"), &format!("{second}_")) {
            let provider = format!("{of}-{name}");
            if used.contains(&value) {
                self.log
                    .warn(skipped, &[("provider", provider.as_str().into())]);
                continue;
            }
            self.check(of)?;
            let address = match of {
                "telegram" => self.telegram(&value),
                _ => Address::Unknown,
            };
            platforms.push(Platform::new(&provider, address));
            used.insert(value);
        }
        Ok(())
    }
}

/// `variables` names all settings there are.
pub fn from_env(env: Env, variables: &[&str], log: &Logger) -> Result<Vec<Platform>, String> {
    let reading = Reading {
        env,
        variables,
        log,
    };
    let mut platforms = Vec::new();
    for (provider, needed) in NEEDED {
        let is_set_up = needed.iter().all(|name| reading.value(name).is_some());
        // Installing bots in workspaces replaces the one bot for all of Slack.
        let is_replaced = provider == "slack" && reading.value("SLACK_CLIENT_ID").is_some();
        if is_set_up && !is_replaced {
            let address = match provider {
                "sendblue" => {
                    let number = reading.value("SENDBLUE_PHONE_NUMBER");
                    number.map_or(Address::Unknown, Address::Known)
                }
                "linq" => reading.number("LINQ_PHONE_NUMBER")?,
                "linq-whatsapp" => reading.number("LINQ_WHATSAPP_PHONE_NUMBER")?,
                "telegram" => {
                    let token = reading.value("TELEGRAM_BOT_TOKEN").unwrap_or_default();
                    reading.telegram(&token)
                }
                _ => Address::Unknown,
            };
            reading.check(provider)?;
            platforms.push(Platform::new(provider, address));
        }
        reading.add_named(&mut platforms, provider)?;
    }
    Ok(platforms)
}
