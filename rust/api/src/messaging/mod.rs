//! Chat apps in which people write to their bots. Mirrors `configuredMessaging` in
//! `packages/adapters/src/server/server-foundation.ts` and what it puts together. Messages that
//! come in and go out are still handled by the TypeScript API and the worker.

pub mod channels;
pub mod connections;
pub mod forms;
pub mod identities;
pub mod lines;
mod phones;
mod platforms;
pub mod settings;
pub mod slack;
mod telegram;
pub mod workspaces;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use futures_util::future::join_all;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, trim};
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use rakazo_core::sealed::digest;
use rakazo_core::secrets::Secret;
use url::Url;

pub use platforms::name;
use platforms::{Address, Platform};
use settings::Saved;
use slack::Slack;
use telegram::Telegram;
use workspaces::APP;

use crate::rpc::Call;
use crate::rpc::error::Error;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A Telegram bot of the server, by what its settings were when it was first asked for its name.
type Managed = (String, Arc<Telegram>);

pub struct Messaging {
    /// Those that the environment connects.
    platforms: Vec<Platform>,
    /// Whether chat apps can be connected without the environment: by administrators for everyone,
    /// and by members for themselves.
    pub has_settings: bool,
    /// Whether writing to a bot opens an account.
    pub open_signup: bool,
    /// The bot that answers the server's channels.
    pub channel_bot: Option<String>,
    /// Set where members connect workspaces of their own, which replaces the server's one bot.
    pub slack: Option<Slack>,
    /// Where other services post to, as far as is known.
    inbound: Option<String>,
    /// The same, or a guess.
    webhooks: String,
    telegram_place: Option<String>,
    telegram: Mutex<Option<Managed>>,
    /// The names that catalogs give the apps in which people can write to bots here.
    apps: HashSet<String>,
}

/// The chat apps as they are set up now.
pub struct Connected {
    /// Everything an administrator can connect, with what they saved.
    pub saved: Vec<(&'static str, Option<Saved>)>,
    pub providers: Vec<String>,
}

impl Connected {
    /// Whether an administrator's settings, even paused ones, replace the environment's.
    fn is_saved(&self, provider: &str) -> bool {
        let mut saved = self.saved.iter();
        saved.any(|(known, saved)| *known == provider && saved.is_some())
    }

    fn enabled(&self) -> impl Iterator<Item = &Saved> {
        let saved = self.saved.iter().filter_map(|(_, saved)| saved.as_ref());
        saved.filter(|saved| saved.config.enabled)
    }
}

/// The address of a page of the API. Nothing is known before it where the origin is not.
fn address(origin: &str, path: &str) -> Result<String, Failure> {
    if origin.is_empty() {
        return Ok(path.to_owned());
    }
    let address = Url::parse(origin).and_then(|origin| origin.join(path));
    let address = address.map_err(|_| Failure::new("Invalid URL"))?;
    Ok(address.into())
}

impl Messaging {
    /// `variables` names all settings there are. `has_model` tells whether bots can answer those
    /// who open an account by writing to one, and `published` where the server's own routes are
    /// published.
    pub fn from_env(
        env: Env,
        variables: &[&str],
        has_model: bool,
        published: Option<String>,
        log: &Logger,
    ) -> Result<Self, String> {
        let optional = |name: &str| {
            let value = env(name)?;
            let value = trim(&value);
            (!value.is_empty()).then(|| value.to_owned())
        };
        let open_signup = env("MESSAGING_OPEN_SIGNUP").as_deref() == Some("true");
        let has_settings = has_model || !open_signup;
        let mut platforms = platforms::from_env(env, variables, log)?;
        if !has_settings {
            platforms.clear();
        }
        let api = env("API_URL").unwrap_or_else(|| crate::config::DEFAULT_API_URL.into());
        let client = optional("SLACK_CLIENT_ID");
        let secret = optional("SLACK_CLIENT_SECRET");
        let is_wanted = client.is_some() || secret.is_some();
        let slack = client
            .zip(secret)
            .filter(|_| optional("SLACK_SIGNING_SECRET").is_some() && !api.is_empty());
        if is_wanted && slack.is_none() {
            let message = "Slack workspace installs require client ID, client secret, signing secret and API_URL";
            return Err(message.into());
        }
        let slack = slack
            .map(|(client, secret)| {
                let back = address(&api, "/api/v1/messaging/install/slack/callback");
                Ok::<_, String>(Slack {
                    client,
                    secret: Secret::new(secret),
                    back: back.map_err(|error| error.to_string())?,
                })
            })
            .transpose()?;
        let mut apps = HashSet::new();
        let installed = slack.as_ref().map(|_| APP);
        let providers = platforms.iter().map(|one| one.provider.as_str());
        for provider in providers.chain(installed) {
            // One more bot or line of an app is still that app.
            let base = ["telegram", "photon"]
                .into_iter()
                .find(|base| provider.starts_with(base));
            for id in [provider, base.unwrap_or(provider)] {
                apps.insert(id.to_owned());
                apps.insert(name(id).to_lowercase());
            }
        }
        let inbound = published.or_else(|| optional("API_URL"));
        Ok(Self {
            platforms,
            has_settings,
            open_signup,
            channel_bot: optional("TEAM_CHAT_BOT_ID").or_else(|| optional("SLACK_RAKAZO_BOT_ID")),
            slack,
            webhooks: inbound.clone().unwrap_or(api),
            inbound,
            telegram_place: env("TELEGRAM_API_BASE_URL"),
            telegram: Mutex::default(),
            apps,
        })
    }

    /// Whether one of an app's names in a catalog is that of a chat app here.
    pub fn is_app<const N: usize>(&self, names: [&str; N]) -> bool {
        let mut names = names.into_iter();
        names.any(|name| self.apps.contains(&trim(name).to_lowercase()))
    }

    /// The chat app that members connect workspaces of.
    pub fn workspaces(&self) -> Option<&'static str> {
        self.slack.as_ref().map(|_| APP)
    }

    /// Where a chat app posts what is written to the server's bot.
    pub fn webhook(&self, provider: &str) -> Result<String, Failure> {
        let path = format!("/api/v1/messaging/webhook/{provider}");
        address(&self.webhooks, &path)
    }

    /// The same for a member's own line.
    fn own_webhook(&self, provider: &str, id: &str) -> Result<String, Failure> {
        let path = format!("/api/v1/messaging/webhook/{provider}/{id}");
        address(self.inbound.as_deref().unwrap_or_default(), &path)
    }

    pub async fn connected(&self, call: &Call) -> Result<Connected, Error> {
        let mut connected = Connected {
            saved: Vec::new(),
            providers: Vec::new(),
        };
        if self.has_settings {
            connected.saved = settings::load_all(call).await?;
        }
        let of_env = self.platforms.iter().map(|one| one.provider.as_str());
        let of_env = of_env.filter(|provider| !connected.is_saved(provider));
        let enabled = connected.enabled().map(|saved| saved.config.provider);
        let all = of_env.chain(enabled);
        let own = self.workspaces();
        let providers: Vec<String> = all
            .filter(|provider| Some(*provider) != own)
            .chain(own)
            .map(str::to_owned)
            .collect();
        connected.providers = providers;
        Ok(connected)
    }

    /// The server's own Telegram bot, asked for its name anew once its settings changed.
    fn telegram(&self, saved: &Saved) -> Option<Arc<Telegram>> {
        let token = saved.config.value("botToken")?.as_str()?;
        let settings = digest(json_text(&Value::from(saved.config.object())));
        let mut managed = hold(&self.telegram);
        if let Some((known, bot)) = managed.as_ref()
            && *known == settings
        {
            return Some(bot.clone());
        }
        let bot = Arc::new(Telegram::new(self.telegram_place.clone(), token));
        *managed = Some((settings, bot.clone()));
        Some(bot)
    }

    /// Where people write to the bots, by app. One whose service does not answer is left out.
    pub async fn addresses(&self, call: &Call, connected: &Connected) -> Object {
        let mut found: Vec<(&str, Address)> = Vec::new();
        for platform in &self.platforms {
            if !connected.is_saved(&platform.provider) {
                let address = match &platform.address {
                    Address::Asked(bot) => Address::Asked(bot.clone()),
                    Address::Known(address) => Address::Known(address.clone()),
                    Address::Unknown => continue,
                };
                found.push((&platform.provider, address));
            }
        }
        let mut has_telegram = false;
        for saved in connected.enabled() {
            let config = &saved.config;
            if config.provider == "telegram" {
                has_telegram = true;
                let bot = self.telegram(saved);
                found.extend(bot.map(|bot| (config.provider, Address::Asked(bot))));
            } else if let Some(address) = config.address() {
                found.push((config.provider, Address::Known(address.into())));
            }
        }
        if !has_telegram {
            *hold(&self.telegram) = None;
        }
        let services = &call.services;
        let mut asked = Vec::new();
        for (provider, address) in found {
            asked.push(async move {
                let address = match address {
                    Address::Unknown => None,
                    Address::Known(address) => Some(address),
                    Address::Asked(bot) => {
                        let asking = bot.address(&services.outside.plain, &services.log);
                        let label = "resolve messaging link address";
                        services.log.best_effort(label, asking).await.flatten()
                    }
                };
                address.map(|address| (provider.to_owned(), address))
            });
        }
        let mut addresses = Object::new();
        for (provider, address) in join_all(asked).await.into_iter().flatten() {
            addresses.insert(provider, address);
        }
        addresses
    }
}
