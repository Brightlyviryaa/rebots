//! The API's environment, read once. Anything invalid refuses to start. The variables are the
//! TypeScript API's, plus `API_UPSTREAM`.

use std::path::{Path, PathBuf};

use http::header::HeaderName;
use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::forward::Target;
use rakazo_core::hosts::is_private_network_host;
use rakazo_core::js::{is_space, length, parse_json, parse_number, safe_integer, trim};
use rakazo_core::logging::Logger;
use rakazo_core::patterns::Pattern;
use rakazo_core::secrets::{Secret, auth_secret};
use url::Url;

use crate::http::client_build::{Minimums, deployed_web_build};
use crate::http::client_ip::ClientIp;
use crate::http::origins::Origins;
use crate::integrations::servers::default_clients::{self, Clients};
use crate::memory::MemoryBudget;
use crate::models::catalog::computer;
use crate::models::deployment::Models;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

const DEFAULT_WEB_ORIGIN: &str = "http://127.0.0.1:5173";
const DEFAULT_API_URL: &str = "http://127.0.0.1:3100";
const MIB: usize = 1024 * 1024;
/// A file's default size limit, in MiB.
const UPLOAD_MIB: usize = 10;
const MIN_REQUEST_BYTES: usize = 16 * MIB;
/// How many files a message may carry, and the most an operator can allow.
const ATTACHMENTS: i32 = 10;
const MOST_ATTACHMENTS: i32 = 100;

/// What this deployment offers.
#[derive(Clone)]
pub struct Site {
    pub memory: MemoryBudget,
    /// Where the web app is.
    pub web_origin: Url,
    /// Whether members can pair computers of their own.
    pub user_devices: bool,
    /// Whether websites can see a bot arrive from its owner's computer.
    pub browser_egress: bool,
    /// Where bots have email addresses, if they can.
    pub mail_domain: Option<String>,
    /// Whether the server sends account email, so that people can prove their address.
    pub sends_email: bool,
    /// Whether bots can send email.
    pub bots_send_email: bool,
    /// Whether organizations pay for seats here.
    pub billing: bool,
    /// Whether apps can be connected through a provider the server's settings name.
    pub connects_apps: bool,
    /// The providers set up here that offer the same as a preset of a tool server, in its place.
    pub replacements: Vec<String>,
    /// The clients for signing in to tool servers, unless administrators saved others.
    pub default_clients: Clients,
    /// Whether the server reaches Apple's notification service itself.
    pub apns: bool,
    /// What Expo wants to see from a project that restricts who may send.
    pub expo_token: Option<Secret>,
    /// Whether a provider of product analytics is chosen.
    pub analytics: bool,
    /// Addresses whose accounts administer this server.
    pub admins: Vec<String>,
    /// The commit this server was built from.
    pub revision: Option<String>,
    /// Whether to ask GitHub how far behind that commit is.
    pub checks_releases: bool,
    /// The service that updates this server.
    pub updater: Option<Updater>,
    /// Whether another store than the database keeps members' secrets.
    pub secrets_elsewhere: bool,
    /// Whether services outside this server may keep the values of members' logins.
    pub login_providers: bool,
    /// Whether credentials may go to plain HTTP servers on the owner's own network.
    pub private_http_secrets: bool,
    /// The public origin that other services post to, where the deployment publishes one.
    pub inbound_origin: Option<String>,
    pub api_keys: KeyLimits,
    /// Whether a provider sends bots to meetings.
    pub meetings: bool,
    /// How many seconds a bot's call rings, where bots may call.
    pub call_rings: Option<f64>,
    /// The model this server offers, and what checks actions here.
    pub models: Models,
    /// Whether members buy the use of models here.
    pub sells_models: bool,
    /// Whether a provider pays online purchases for bots.
    pub payment_wallet: bool,
    /// Whether runs follow a script instead of a model.
    pub scripted: bool,
    pub computers: Computers,
    /// The operator's own pages in the app's menu.
    pub nav_links: Value,
    /// Whether files are kept in object storage instead of on this server's disk.
    pub object_storage: bool,
    /// The largest file, in bytes, and how many a message may carry.
    pub upload_bytes: usize,
    pub attachments: i32,
    /// Whether administrators can add tool servers that run as commands on this server.
    pub command_servers: bool,
    /// Where services are searched, in place of a public catalog that members choose to ask.
    pub integrations_catalog: Option<String>,
    /// Whether people are sorted between two ways of picking their first model.
    pub compares_model_pickers: bool,
}

/// Where bots' computers run.
#[derive(Clone)]
pub struct Computers {
    pub provider: String,
    /// Whether the settings say where they run.
    pub in_settings: bool,
    /// Whether the desktop app started this server, whose computer bots can then use.
    pub on_desktop: bool,
    /// What a new computer is set to run on, whether or not that is ready.
    pub kind: String,
    /// Whether a new bot gets a computer of its own unless its maker says otherwise.
    pub dedicated: bool,
    /// How many computers one person may have in use, where that is limited.
    pub most: Option<i64>,
}

impl Computers {
    fn from_env(env: Env) -> Result<Self, String> {
        let chosen = env("SANDBOX_PROVIDER").map(|chosen| trim(&chosen).to_owned());
        let chosen = chosen.unwrap_or_else(|| "docker".into());
        let missing = computer(&chosen)
            .is_some_and(|known| known.required.iter().any(|name| !is_given(env, name)));
        // Production reaches Docker only through the supervisor.
        let alone = chosen == "docker"
            && env("NODE_ENV").as_deref() == Some("production")
            && !is_given(env, "SANDBOX_SUPERVISOR_TOKEN");
        let none = chosen.is_empty() || missing || alone;
        let dedicated = match optional(env, "COMPUTER_DEFAULT_MODE").as_deref() {
            None | Some("team") => false,
            Some("dedicated") => true,
            Some(_) => return Err("COMPUTER_DEFAULT_MODE must be team or dedicated".into()),
        };
        let most = optional(env, "SANDBOX_MAX_COMPUTERS_PER_USER").filter(|most| most != "0");
        let whole = |most: String| parse_number(&most).and_then(safe_integer);
        let most = most.map(|most| whole(most).filter(|most| *most > 0));
        if most == Some(None) {
            let message = "SANDBOX_MAX_COMPUTERS_PER_USER must be a positive integer, or 0 for no configured cap";
            return Err(message.into());
        }
        Ok(Self {
            provider: if none { "none".into() } else { chosen },
            in_settings: env("COMPUTER_SETTINGS_ENABLED").as_deref() == Some("true"),
            on_desktop: is_given(env, "RAKAZO_DESKTOP_STACK_TOKEN"),
            kind: env("SANDBOX_PROVIDER").unwrap_or_else(|| "docker".into()),
            dedicated,
            most: most.flatten(),
        })
    }
}

/// The operator's links, which only open pages of this origin that the app does not answer.
fn nav_links(env: Env, contract: &Contract) -> Result<Value, String> {
    let Some(given) = optional(env, "RAKAZO_NAV_LINKS") else {
        return Ok(Value::Array(Vec::new()));
    };
    let links = parse_json::<Value>(&given).map_err(|_| "RAKAZO_NAV_LINKS must be a JSON array")?;
    let links = contract.shape("site/links", &links).map_err(|issues| {
        let reasons = issues.iter().map(|issue| issue.message());
        format!(
            "Invalid RAKAZO_NAV_LINKS: {}",
            reasons.collect::<Vec<_>>().join("; ")
        )
    })?;
    let mut ids: Vec<_> = links
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(|link| link.at("id").as_str())
        .collect();
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() == count {
        Ok(links)
    } else {
        Err("Invalid RAKAZO_NAV_LINKS: two links have the same id".into())
    }
}

#[derive(Clone, Copy)]
pub struct KeyLimits {
    pub per_account: i64,
    pub requests_per_minute: i32,
}

/// Where the updater listens, and what it knows this server by.
#[derive(Clone)]
pub struct Updater {
    pub url: String,
    pub token: Secret,
}

/// The settings that let members connect apps through a provider.
const APPS: [&str; 6] = [
    "COMPOSIO_API_KEY",
    "DIGITALOCEAN_ACTION_GATEWAY_TOKEN",
    "DIGITALOCEAN_TOKEN",
    "PIPEDREAM_CLIENT_ID",
    "PIPEDREAM_CLIENT_SECRET",
    "PIPEDREAM_PROJECT_ID",
];
const APNS: [&str; 3] = [
    "APNS_VOIP_KEY_ID",
    "APNS_VOIP_TEAM_ID",
    "APNS_VOIP_PRIVATE_KEY",
];

impl Site {
    /// The address of a page of the web app.
    pub fn page(&self, path: &str) -> String {
        let url = self.web_origin.join(path);
        url.unwrap_or_else(|_| self.web_origin.clone()).into()
    }
}

pub struct Settings {
    /// The folder that files are kept in, which the TypeScript API keeps them in too.
    pub data: PathBuf,
    /// Where the TypeScript API answers what is not ported.
    pub upstream: Target,
    pub site: Site,
    pub auth_url: String,
    pub auth_secret: Secret,
    /// Accounts have to prove their address before they may sign in.
    pub verified_only: bool,
    pub origins: Origins,
    pub client_ip: ClientIp,
    pub minimums: Minimums,
    pub web_build: Option<String>,
    pub request_bytes: usize,
    pub too_large: String,
}

/// An origin links are built from. Trailing slashes are dropped, because a provider treats
/// `https://host//path` as another address.
fn origin(value: Option<String>, fallback: &str, name: &str) -> Result<String, String> {
    let value = value.unwrap_or_default();
    let configured = match trim(&value) {
        "" => fallback,
        configured => configured,
    };
    let origin = configured.trim_end_matches('/');
    let known = Url::parse(origin).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    if known {
        Ok(origin.to_owned())
    } else {
        Err(format!("{name} must be an absolute http(s) URL"))
    }
}

fn listed(value: Option<String>) -> Vec<String> {
    let value = value.unwrap_or_default();
    let entries = value.split(|character| character == ',' || is_space(character));
    let entries = entries.filter(|entry| !entry.is_empty());
    entries.map(str::to_owned).collect()
}

/// Extra origins trusted for sign-in, exactly as they are written.
fn extra_origins(value: Option<String>, log: &Logger) -> Vec<String> {
    let read = |entry: &String| {
        let url = Url::parse(entry).ok()?;
        let bare = url.path() == "/"
            && url.query().unwrap_or_default().is_empty()
            && url.fragment().unwrap_or_default().is_empty()
            && url.username().is_empty()
            && url.password().is_none();
        let allowed = match url.scheme() {
            "https" => true,
            "http" => is_private_network_host(url.host_str()?),
            _ => false,
        };
        (bare && allowed).then(|| url.origin().ascii_serialization())
    };
    let entries = listed(value);
    let origins = entries.iter().filter_map(|entry| {
        let origin = read(entry);
        if origin.is_none() {
            // The entry is not logged: it may carry credentials.
            log.warn("ignoring invalid RAKAZO_EXTRA_AUTH_ORIGINS entry", &[]);
        }
        origin
    });
    origins.collect()
}

/// A setting that is on or off.
pub fn flag(env: Env, name: &str, fallback: bool) -> Result<bool, String> {
    let value = env(name).unwrap_or_default();
    match trim(&value).to_lowercase().as_str() {
        "" => Ok(fallback),
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(format!("{name} must be true or false")),
    }
}

/// A setting without the space around it, unless it is empty.
fn optional(env: Env, name: &str) -> Option<String> {
    let value = env(name)?;
    Some(trim(&value).to_owned()).filter(|value| !value.is_empty())
}

fn positive(env: Env, name: &str, fallback: i32, most: i32) -> Result<i32, String> {
    let Some(value) = optional(env, name) else {
        return Ok(fallback);
    };
    let digits = value.bytes().all(|byte| byte.is_ascii_digit());
    let number = value
        .parse()
        .ok()
        .filter(|number| digits && (1..=most).contains(number));
    number.ok_or_else(|| format!("{name} must be an integer from 1 to {most}"))
}

/// Where the provider that publishes this deployment's inbound routes serves them.
fn inbound_origin(env: Env) -> Result<Option<String>, String> {
    let lowercase = |name: &str| optional(env, name).map(|value| value.to_lowercase());
    match lowercase("INGRESS_PROVIDER").as_deref() {
        None | Some("none") => Ok(None),
        Some("manual") => {
            let given = optional(env, "INGRESS_PUBLIC_URL")
                .ok_or("INGRESS_PROVIDER=manual needs INGRESS_PUBLIC_URL")?;
            let url = Url::parse(&given).ok().filter(|url| {
                let bare = format!("{}/", url.origin().ascii_serialization());
                url.scheme() == "https" && url.as_str() == bare
            });
            let url = url.ok_or("INGRESS_PUBLIC_URL must be an HTTPS origin, with no path")?;
            Ok(Some(url.origin().ascii_serialization()))
        }
        Some("tailscale") => {
            let tailnet = lowercase("TAILSCALE_INGRESS_TAILNET");
            let tailnet = tailnet
                .map(|name| name.strip_suffix('.').unwrap_or(&name).to_owned())
                .filter(|name| !name.is_empty());
            let (hostname, tailnet) = lowercase("TAILSCALE_INGRESS_HOSTNAME")
                .zip(tailnet)
                .ok_or("This ingress provider needs TAILSCALE_INGRESS_HOSTNAME and _TAILNET")?;
            Ok(Some(format!("https://{hostname}.{tailnet}")))
        }
        Some(kind) => Err(format!("Unknown ingress provider \"{kind}\"")),
    }
}

/// Calls in the app are on unless they are turned off.
fn call_rings(env: Env) -> Option<f64> {
    let given = env("PHONE_CALL_RING_SECONDS")
        .as_deref()
        .and_then(parse_number);
    let seconds = given.filter(|seconds| seconds.is_finite() && *seconds > 0.0);
    let enabled = env("PHONE_CALLS_ENABLED").map(|enabled| trim(&enabled).to_lowercase());
    let off = matches!(enabled.as_deref(), Some("false" | "0" | "off" | "no"));
    (!off).then_some(seconds.unwrap_or(45.0))
}

fn updater(env: Env) -> Result<Option<Updater>, String> {
    let Some(url) = optional(env, "RAKAZO_UPDATER_URL") else {
        return Ok(None);
    };
    let known = Url::parse(&url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    if !known {
        return Err("RAKAZO_UPDATER_URL must be an http:// or https:// URL.".into());
    }
    let url = url.trim_end_matches('/').to_owned();
    let token = optional(env, "RAKAZO_UPDATER_TOKEN").map(Secret::new);
    Ok(token.map(|token| Updater { url, token }))
}

fn is_given(env: Env, name: &str) -> bool {
    env(name).is_some_and(|value| !trim(&value).is_empty())
}

/// Whether the stand-in for a provider is switched on, which production ignores.
fn emulated(env: Env, name: &str) -> bool {
    env("NODE_ENV").as_deref() != Some("production") && env(name).as_deref() == Some("true")
}

/// Whether a provider of account email is chosen.
fn sends_email(env: Env) -> Result<bool, String> {
    let provider = env("EMAIL_PROVIDER").unwrap_or_default();
    let chosen = match trim(&provider) {
        "" => is_given(env, "SMTP_URL"),
        "none" => false,
        "smtp" | "resend" => true,
        _ => return Err("EMAIL_PROVIDER must be none, smtp, or resend".into()),
    };
    Ok(chosen || emulated(env, "EMAIL_EMULATOR"))
}

/// Whether organizations pay through a provider. A partial configuration counts, since the
/// TypeScript API refuses to start with it.
fn billing(env: Env) -> bool {
    let stripe = [
        "STRIPE_SECRET_KEY",
        "STRIPE_WEBHOOK_SECRET",
        "STRIPE_PRICE_ID",
    ];
    stripe.iter().any(|name| is_given(env, name)) || emulated(env, "BILLING_EMULATOR")
}

/// The domain whose mail reaches bots, where this server receives any.
fn mail_domain(env: Env) -> Result<Option<String>, String> {
    static DOMAIN: Pattern = Pattern::new(
        r"^(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:[a-z]{2,63}|xn--[a-z0-9-]{0,58}[a-z0-9])$",
        "",
    );
    let domain = optional(env, "INBOUND_EMAIL_DOMAIN").map(|domain| domain.to_lowercase());
    let secret = optional(env, "INBOUND_EMAIL_SECRET");
    let (domain, secret) = match (domain, secret) {
        (None, None) => return Ok(None),
        (Some(domain), Some(secret)) => (domain, secret),
        _ => return Err("Set INBOUND_EMAIL_DOMAIN and INBOUND_EMAIL_SECRET together".into()),
    };
    if !DOMAIN.is_in(&domain) {
        let message = "INBOUND_EMAIL_DOMAIN must be a domain name such as bots.example.com";
        return Err(message.into());
    }
    if length(&secret) < 32 {
        return Err("INBOUND_EMAIL_SECRET must be at least 32 characters".into());
    }
    Ok(Some(domain))
}

fn upload_mib(value: Option<String>) -> Result<usize, String> {
    let value = value.unwrap_or_default();
    let value = trim(&value);
    if value.is_empty() {
        return Ok(UPLOAD_MIB);
    }
    let digits = value.bytes().all(|byte| byte.is_ascii_digit());
    let mib = parse_number(value).and_then(safe_integer);
    let mib = mib.and_then(|mib| usize::try_from(mib).ok());
    // The largest whose size in bytes, twice over, JavaScript can still count exactly.
    let most = 9_007_199_254_740_991 / (2 * MIB);
    mib.filter(|mib| digits && (1..=most).contains(mib))
        .ok_or_else(|| {
            "MAX_UPLOAD_SIZE_MB must be a positive integer number of MiB within the safe byte range"
                .into()
        })
}

fn replacements(env: Env) -> Vec<String> {
    let apps = env("COMPOSIO_API_KEY").filter(|key| !key.is_empty());
    let services = env("PAID_SERVICES_PROVIDER").unwrap_or_default();
    let services = trim(&services).to_lowercase();
    let services = Some(services).filter(|kind| !matches!(kind.as_str(), "" | "disabled"));
    let apps = apps.map(|_| "composio".to_owned());
    apps.into_iter().chain(services).collect()
}

impl Settings {
    /// `root` is the folder the API runs in, where the built web app is.
    pub fn load(env: Env, root: &Path, contract: &Contract, log: &Logger) -> Result<Self, String> {
        let upstream = env("API_UPSTREAM").ok_or("API_UPSTREAM is not set")?;
        let web_origin = origin(env("WEB_ORIGIN"), DEFAULT_WEB_ORIGIN, "WEB_ORIGIN")?;
        let auth_url = origin(env("BETTER_AUTH_URL"), &web_origin, "BETTER_AUTH_URL")?;
        let api_url = env("API_URL").unwrap_or_else(|| DEFAULT_API_URL.into());
        let extra = extra_origins(env("RAKAZO_EXTRA_AUTH_ORIGINS"), log);
        let production = env("NODE_ENV").as_deref() == Some("production");
        let header = env("CLIENT_IP_HEADER").unwrap_or_default();
        let header = match trim(&header) {
            "" => HeaderName::from_static("x-forwarded-for"),
            name => HeaderName::from_bytes(name.to_lowercase().as_bytes())
                .map_err(|_| "CLIENT_IP_HEADER is not the name of a header")?,
        };
        let upload = upload_mib(env("MAX_UPLOAD_SIZE_MB"))?;
        // Room for base64 and the JSON around it.
        let request_bytes = (upload * MIB).div_ceil(3) * 4 + MIB;
        let allowlist = env("SIGNUP_ALLOWLIST").unwrap_or_default();
        let web = Url::parse(&web_origin).map_err(|error| error.to_string())?;
        let kilobytes = env("RAKAZO_BOT_MEMORY_MAX_KB");
        let kilobytes = kilobytes.and_then(|text| parse_number(&text));
        let user_devices = flag(env, "USER_DEVICES_ENABLED", true)?;
        let site = Site {
            memory: MemoryBudget::new(kilobytes.and_then(safe_integer)),
            user_devices,
            browser_egress: user_devices && web.scheme() == "https",
            mail_domain: mail_domain(env)?,
            web_origin: web,
            sends_email: sends_email(env)?,
            bots_send_email: is_given(env, "BOT_EMAIL_SMTP_URL") || emulated(env, "EMAIL_EMULATOR"),
            billing: billing(env),
            analytics: !matches!(
                env("ANALYTICS_PROVIDER").as_deref(),
                None | Some("" | "none")
            ),
            admins: listed(env("RAKAZO_ADMIN_EMAILS"))
                .iter()
                .map(|email| email.to_lowercase())
                .collect(),
            revision: optional(env, "GIT_SHA").or_else(|| optional(env, "RAKAZO_GIT_SHA")),
            checks_releases: flag(env, "RELEASE_CHECK_ENABLED", true)?,
            updater: updater(env)?,
            secrets_elsewhere: !matches!(
                trim(&env("SECRET_STORE").unwrap_or_default()),
                "" | "encrypted"
            ),
            login_providers: optional(env, "RAKAZO_CREDENTIAL_PROVIDER_ORIGINS").is_some(),
            private_http_secrets: env("RAKAZO_SECRETS_ALLOW_PRIVATE_HTTP").as_deref() == Some("1"),
            inbound_origin: inbound_origin(env)?,
            api_keys: KeyLimits {
                per_account: positive(env, "MAX_API_KEYS_PER_ACCOUNT", 50, i32::MAX)?.into(),
                requests_per_minute: positive(env, "API_KEY_REQUESTS_PER_MINUTE", 60, i32::MAX)?,
            },
            meetings: optional(env, "MEETING_PROVIDER").is_some(),
            call_rings: call_rings(env),
            models: Models::from_env(env)?,
            sells_models: env("MODEL_CREDIT_OFFERINGS").is_some(),
            payment_wallet: matches!(
                trim(&env("PAYMENT_WALLET_PROVIDER").unwrap_or_default())
                    .to_lowercase()
                    .as_str(),
                "link" | "emulator"
            ),
            scripted: env("AGENT_RUNTIME").as_deref() == Some("scripted"),
            computers: Computers::from_env(env)?,
            nav_links: nav_links(env, contract)?,
            object_storage: optional(env, "OBJECT_STORAGE_BUCKET").is_some(),
            upload_bytes: upload * MIB,
            attachments: positive(
                env,
                "MAX_ATTACHMENTS_PER_MESSAGE",
                ATTACHMENTS,
                MOST_ATTACHMENTS,
            )?,
            command_servers: env("MCP_STDIO_ENABLED").as_deref() == Some("true")
                && env("MCP_STDIO_ALLOWED_COMMANDS")
                    .is_some_and(|commands| commands.split(',').any(|name| !trim(name).is_empty())),
            integrations_catalog: optional(env, "INTEGRATIONS_CATALOG_URL"),
            compares_model_pickers: env("EXPERIMENTS").is_some_and(|running| {
                running
                    .split(',')
                    .any(|key| trim(key) == "trial-model-picker")
            }),
            expo_token: optional(env, "EXPO_ACCESS_TOKEN").map(Secret::new),
            replacements: replacements(env),
            default_clients: Clients::parse(
                &env(default_clients::ENV).unwrap_or_default(),
                default_clients::ENV,
            )?,
            connects_apps: APPS
                .iter()
                .any(|name| env(name).is_some_and(|value| !value.is_empty())),
            apns: APNS
                .iter()
                .any(|name| env(name).is_some_and(|value| !value.is_empty())),
        };
        Ok(Self {
            data: root.join(env("DATA_DIR").as_deref().unwrap_or("data")),
            site,
            upstream: Target::parse("API_UPSTREAM", &upstream)?,
            origins: Origins::new(&web_origin, &[&api_url, &auth_url], extra, production)?,
            auth_url,
            auth_secret: auth_secret(env)?,
            verified_only: !trim(&allowlist).is_empty(),
            client_ip: ClientIp::new(listed(env("TRUSTED_PROXIES")), header)?,
            minimums: Minimums::parse(&env("RAKAZO_MIN_CLIENT_BUILD").unwrap_or_default())?,
            web_build: deployed_web_build(&root.join("apps/web/dist/build-id")),
            request_bytes: request_bytes.max(MIN_REQUEST_BYTES),
            too_large: format!("Request body is too large. Upload limit: {upload} MiB per file."),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use super::*;

    fn load(name: &str, value: &str) -> Result<Settings, String> {
        let env = |asked: &str| match asked {
            _ if asked == name => Some(value.to_owned()),
            "API_UPSTREAM" => Some("http://127.0.0.1:3101".into()),
            "NODE_ENV" => Some("test".into()),
            _ => None,
        };
        let log = Logger::to_sink("rakazo-test", |_| {});
        static CONTRACT: LazyLock<Contract> = LazyLock::new(|| Contract::load().unwrap());
        Settings::load(&env, Path::new("."), &CONTRACT, &log)
    }

    #[test]
    fn refuses_to_start_with_settings_it_cannot_read() {
        assert_eq!(load("", "").unwrap().request_bytes, 16 * MIB);
        assert_eq!(
            load("MAX_UPLOAD_SIZE_MB", "30").unwrap().request_bytes,
            41 * MIB
        );
        assert_eq!(
            load("WEB_ORIGIN", " https://a.example// ")
                .unwrap()
                .auth_url,
            "https://a.example"
        );
        for (name, value) in [
            ("API_UPSTREAM", "ftp://a.example"),
            ("WEB_ORIGIN", "a.example"),
            ("MAX_UPLOAD_SIZE_MB", "1.5"),
            ("MAX_UPLOAD_SIZE_MB", "99999999999999"),
            ("CLIENT_IP_HEADER", "a b"),
            ("TRUSTED_PROXIES", "10.0.0.0/8, 10.0.0.0/40"),
            ("USER_DEVICES_ENABLED", "maybe"),
            ("EMAIL_PROVIDER", "pigeon"),
            ("RAKAZO_UPDATER_URL", "updater:3400"),
            ("RAKAZO_MIN_CLIENT_BUILD", "web"),
            ("INGRESS_PROVIDER", "manual"),
            ("API_KEY_REQUESTS_PER_MINUTE", "0"),
            ("MAX_API_KEYS_PER_ACCOUNT", "2147483648"),
            ("MAX_ATTACHMENTS_PER_MESSAGE", "101"),
            ("RAKAZO_LOCAL_MODELS", r#"[{"id":"a","label":"A"}]"#),
            ("RAKAZO_NAV_LINKS", "{}"),
            (
                "RAKAZO_NAV_LINKS",
                r#"[{"id":"a","label":"A","path":"/x/..%2fapi"}]"#,
            ),
        ] {
            assert!(load(name, value).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn knows_which_services_the_typescript_api_uses() {
        for (name, value, sends_email, billing) in [
            ("", "", false, false),
            ("EMAIL_PROVIDER", " smtp ", true, false),
            ("EMAIL_PROVIDER", "none", false, false),
            ("SMTP_URL", "smtp://mail.example", true, false),
            ("EMAIL_EMULATOR", "true", true, false),
            ("STRIPE_SECRET_KEY", "sk_test", false, true),
            ("BILLING_EMULATOR", "true", false, true),
        ] {
            let site = load(name, value).unwrap().site;
            assert_eq!(
                (site.sends_email, site.billing),
                (sends_email, billing),
                "{name}"
            );
        }
    }

    #[test]
    fn trusts_only_extra_origins_nobody_can_listen_in_on() {
        let log = Logger::to_sink("rakazo-test", |_| {});
        let given = "https://a.example/,http://10.0.0.5:8080 http://b.example https://c.example/x https://u:p@d.example";
        let origins = extra_origins(Some(given.into()), &log);
        assert_eq!(origins, ["https://a.example", "http://10.0.0.5:8080"]);
    }
}
