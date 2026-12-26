//! The tool servers that are offered by name. Mirrors `mcpPresetCatalogItems` in
//! `packages/adapters/src/integrations/connect-app.ts`; `generated/presets.json` holds the list.

use std::sync::LazyLock;

use rakazo_contract::value::Value;
use rakazo_core::hosts::is_loopback_host;
use rakazo_core::js::trim;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use serde::Deserialize;
use url::Url;

use super::apps::key;
use super::{Limits, usable_server};
use crate::rpc::Call;
use crate::rpc::error::Error;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    /// What is filled in where the person gives the address themselves.
    default_url: Option<String>,
    /// Whether it needs nothing to sign in with.
    #[serde(default)]
    pub no_auth: bool,
    /// Whether one signs in to it in a browser.
    #[serde(default)]
    pub sign_in: bool,
    logo: Option<String>,
    /// Whether the logo is of everything its host serves.
    #[serde(default)]
    host_logo: bool,
    /// What takes only clients registered beforehand, when something does.
    needs_client: Option<Reach>,
    /// The addresses a deployment needs to have for signing in to work.
    sign_in_origins: Option<Vec<String>>,
    /// The provider that offers the same, where it is set up.
    replaced_by: Option<String>,
    /// How to sign in on another device.
    pub device_flow: Option<DeviceFlow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlow {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub client_id: String,
    pub scope: Option<String>,
}

/// What of a preset's server something holds for.
#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Reach {
    Address,
    Host,
}

struct Presets {
    all: Vec<Preset>,
    /// The same as apps read them.
    shown: Vec<Value>,
    /// The addresses of Google's servers that take only clients registered beforehand.
    google: Vec<String>,
}

static PRESETS: LazyLock<Presets> = LazyLock::new(|| {
    let presets = include_str!("../../generated/presets.json");
    let shown: Vec<serde_json::Value> = serde_json::from_str(presets).unwrap_or_default();
    let all: Vec<Preset> = serde_json::from_str(presets).unwrap_or_default();
    let google = all.iter().filter_map(|preset| {
        let url = Url::parse(preset.url.as_ref()?).ok()?;
        let host = url.host_str().unwrap_or_default();
        let is_google = url.port().is_none() && host.ends_with(".googleapis.com");
        (is_google && preset.needs_client.is_some()).then(|| preset.url.clone())?
    });
    Presets {
        google: google.collect(),
        shown: shown.into_iter().map(Value::from).collect(),
        all,
    }
});

/// An address without what follows its path, and what of the preset is at it.
fn page(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    let path = url.path().trim_end_matches('/');
    Some(format!("{}{path}", url.origin().ascii_serialization()))
}

fn is_at_host(preset: &Preset, url: &Url) -> bool {
    let own = preset.url.as_ref().and_then(|own| Url::parse(own).ok());
    url.scheme() == "https" && own.is_some_and(|own| own.host_str() == url.host_str())
}

/// The picture of a known server.
pub fn logo(address: Option<&str>) -> Option<&'static str> {
    let address = address.filter(|address| !address.is_empty())?;
    let url = Url::parse(address).ok()?;
    let mut all = PRESETS.all.iter();
    let of_host = all.find(|preset| preset.host_logo && is_at_host(preset, &url));
    of_host.or_else(|| at(Some(address)))?.logo.as_deref()
}

/// The preset whose server has this address.
pub fn at(address: Option<&str>) -> Option<&'static Preset> {
    let wanted = page(address?)?;
    PRESETS.all.iter().find(|preset| {
        let mut own = [&preset.url, &preset.default_url].into_iter().flatten();
        own.any(|own| page(own).as_ref() == Some(&wanted))
    })
}

/// Whether the server takes only clients that were registered with it beforehand.
pub fn needs_client(address: Option<&str>) -> bool {
    let Some(url) = address.and_then(|address| Url::parse(trim(address)).ok()) else {
        return false;
    };
    PRESETS.all.iter().any(|preset| match preset.needs_client {
        Some(Reach::Host) => is_at_host(preset, &url),
        Some(Reach::Address) => endpoint(preset.url.as_deref()).as_deref() == Some(url.as_str()),
        None => false,
    })
}

pub fn google_servers() -> &'static [String] {
    &PRESETS.google
}

/// The presets that this deployment can connect, and each as apps read it.
pub async fn offered(call: &Call) -> Result<Vec<(&'static Preset, &'static Value)>, Error> {
    let site = &call.services.site;
    let sql = r#"SELECT "id" FROM "integration_provider_configs""#;
    let mut providers = site.replacements.clone();
    for row in call.db.rows(sql, &[]).await? {
        providers.push(row.try_get(0)?);
    }
    let origin = &site.web_origin;
    let host = origin.host_str().unwrap_or_default();
    let is_local = is_loopback_host(host);
    let origin = origin.origin().ascii_serialization();
    let presets = PRESETS.all.iter().zip(&PRESETS.shown);
    let presets = presets.filter(|(preset, _)| {
        let origins = preset.sign_in_origins.as_ref();
        let replaced = preset.replaced_by.as_ref();
        (is_local || origins.is_none_or(|origins| origins.contains(&origin)))
            && !replaced.is_some_and(|provider| providers.contains(provider))
    });
    Ok(presets.collect())
}

/// The preset with this id, however its case was sent.
pub fn preset(id: &str) -> Option<&'static Preset> {
    let id = id.to_lowercase();
    PRESETS
        .all
        .iter()
        .find(|preset| preset.id.to_lowercase() == id)
}

/// The same where it was sent just so.
pub fn exact(id: &str) -> Option<&'static Preset> {
    PRESETS.all.iter().find(|preset| preset.id == id)
}

/// An address as two of them are compared.
pub fn endpoint(address: Option<&str>) -> Option<String> {
    let address = address.filter(|address| !address.is_empty())?;
    Url::parse(address).ok().map(Into::into)
}

/// A tool server that is saved, or an install that adds one.
struct Saved {
    endpoint: Option<String>,
    preset: Option<String>,
    name: Option<String>,
    slug: Option<String>,
}

impl Preset {
    /// Whether the member's bots reach it here, with what it needs to sign in.
    pub async fn is_connected(&self, call: &Call) -> Result<bool, Error> {
        let actor = &call.actor;
        let limits = Limits::of(&call.db, &actor.space_id).await?;
        let (servers, installs) = limits.allowed();
        let params: [&dyn Param; 5] = [
            &actor.space_id,
            &actor.user_id,
            &servers,
            &installs,
            &self.no_auth,
        ];
        let sql = format!(
            r#"SELECT item."endpoint", NULL::jsonb, item."name", item."slug" FROM "mcp_servers" AS item
                WHERE item."endpoint" IS NOT NULL AND ($5 OR item."secretId" <> '') AND {}
            UNION ALL
            SELECT item."source", item."config", NULL, NULL FROM "capability_installs" AS item
                WHERE item."kind" = 'mcp' AND ($5 OR item."secretId" <> '') AND {}"#,
            usable_server("item"),
            limits.usable_install("item")
        );
        for row in call.db.rows(&sql, &params).await? {
            let config: Option<serde_json::Value> = row.try_get(1)?;
            let preset = config.as_ref().and_then(|config| config.get("preset"));
            let saved = Saved {
                endpoint: endpoint(row.try_get(0)?),
                preset: preset
                    .and_then(|preset| preset.as_str())
                    .map(|preset| trim(preset).to_lowercase()),
                name: row.try_get::<_, Option<&str>>(2)?.map(key),
                slug: row.try_get::<_, Option<&str>>(3)?.map(key),
            };
            if self.is(&saved) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is(&self, saved: &Saved) -> bool {
        if let Some(own) = endpoint(self.url.as_deref()) {
            return saved.endpoint.as_ref() == Some(&own);
        }
        let usual = endpoint(self.default_url.as_deref());
        usual.is_some() && saved.endpoint == usual
            || saved.preset.as_ref() == Some(&self.id.to_lowercase())
            || saved.name.as_ref() == Some(&key(&self.name))
            || saved.slug.as_ref() == Some(&key(&self.id))
    }
}
