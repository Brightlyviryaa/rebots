//! The tool servers that are offered by name. Mirrors `mcpPresetCatalogItems` in
//! `packages/adapters/src/integrations/connect-app.ts`; `generated/presets.json` holds the list.

use std::sync::LazyLock;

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
    url: Option<String>,
    /// What is filled in where the person gives the address themselves.
    default_url: Option<String>,
    /// Whether it needs nothing to sign in with.
    #[serde(default)]
    no_auth: bool,
}

static PRESETS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    let presets = include_str!("../../generated/presets.json");
    serde_json::from_str(presets).unwrap_or_default()
});

/// The preset with this id, however its case was sent.
pub fn preset(id: &str) -> Option<&'static Preset> {
    let id = id.to_lowercase();
    PRESETS.iter().find(|preset| preset.id.to_lowercase() == id)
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
