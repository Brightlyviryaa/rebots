//! Plugins: skills and tool servers that come together from a public repository. Mirrors
//! `packages/adapters/src/integrations/plugin-connectors.ts` and `plugin-preview.ts` beside it.

mod actions;
pub mod catalog;
mod classify;
pub mod github;
pub mod install;
pub mod marketplace;
pub mod packs;
pub mod parse;
pub mod parts;
mod paths;
pub mod preview;
mod resources;
pub mod review;
mod rows;
mod servers;
mod skills;
mod skills_prompt;
pub mod source;
pub mod told;

use rakazo_core::failure::Failure;
use rakazo_core::js::json_text;
use rakazo_core::logging::Level;
use rakazo_db::query::Queries;
use serde_json::{Map, Value as Json, json};

use crate::models::outside::Asker;
use crate::rpc::Call;
use github::{File, Reader, aside, check_pin, fetch, sha1};
use parse::{Plugin, parse};
pub use rows::Part;
use source::Source;

/// Where tool servers without a repository are, which were proposed for everyone and accepted.
const LISTED: &str = "https://rakazo.com/mcp/";
const SCHEMA: &str = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json";

/// A plugin that was read.
pub struct Loaded {
    pub plugin: Plugin,
    pub source: Source,
}

impl Loaded {
    /// Its address without a version, by which an install is known.
    pub fn address(&self) -> String {
        self.source.address(None)
    }

    /// The same at the commit that was read.
    pub fn pinned(&self) -> String {
        self.source.address(Some(&self.plugin.commit))
    }
}

/// The name of a plugin made of what people call it.
fn slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for one in name.to_lowercase().chars() {
        match one {
            'a'..='z' | '0'..='9' => slug.push(one),
            _ if slug.ends_with('-') => {}
            _ => slug.push('-'),
        }
    }
    slug.trim_matches('-').to_owned()
}

/// Stands for the commit of a tool server from the list: what the list says of it.
fn listing(
    name: Option<&str>,
    description: Option<&str>,
    website: Option<&str>,
    endpoint: Option<&str>,
) -> String {
    sha1(&[&json_text(&json!([name, description, website, endpoint]))])
}

/// A tool server from the list as a plugin.
async fn listed(call: &Call, id: &str) -> Result<(Vec<File>, String), Failure> {
    let sql = r#"SELECT "name", "description", "website", "endpoint" FROM "plugin_submissions"
        WHERE "id" = $1 AND "status" = 'approved' AND "endpoint" IS NOT NULL"#;
    let row = call.db.first(sql, &[&id]).await?;
    let row = row.ok_or_else(|| Failure::new("Listed MCP server not found"))?;
    let text = |index| {
        let text = row.try_get::<_, Option<String>>(index);
        text.map_err(|error| Failure::of(&error))
    };
    let (name, description) = (text(0)?, text(1)?);
    let (website, endpoint) = (text(2)?, text(3)?);
    let slug = slug(name.as_deref().unwrap_or_default());
    let mut manifest = json!({ "$schema": SCHEMA, "name": slug, "description": description });
    let homepage = website.as_ref().filter(|website| !website.is_empty());
    if let (Some(fields), Some(homepage)) = (manifest.as_object_mut(), homepage) {
        fields.insert("homepage".into(), homepage.as_str().into());
    }
    let server = json!({ "type": "http", "url": endpoint });
    let servers = Map::from_iter([(slug, server)]);
    let file = |path: &str, content: Json| File {
        path: path.into(),
        content: json_text(&content).into(),
        blob: None,
    };
    let files = vec![
        file("plugin.json", manifest),
        file("mcp.json", json!({ "mcpServers": servers })),
    ];
    let commit = listing(
        name.as_deref(),
        description.as_deref(),
        website.as_deref(),
        endpoint.as_deref(),
    );
    Ok((files, commit))
}

fn not_loaded(call: &Call, failure: &Failure) {
    let log = &call.services.log;
    log.emit(Level::Warn, "plugin source not loaded", Some(failure), &[]);
}

/// Reads the plugin at an address that somebody entered.
pub async fn load(call: &Call, address: &str, is_preview: bool) -> Result<Loaded, Failure> {
    let bundled = packs::bundled(address)?;
    let (files, commit, name, source, repository) = match bundled {
        Some(pack) => {
            let name = Some(pack.name.to_owned());
            (pack.files, pack.commit, name, pack.source, None)
        }
        None => {
            let source = Source::parse(address).map_err(Failure::new)?;
            let name = source.folder.as_ref().unwrap_or(&source.git);
            let name = name.rsplit('/').next().map(str::to_owned);
            match source.git.strip_prefix(LISTED) {
                Some(id) => {
                    let (files, commit) = listed(call, id).await?;
                    check_pin(&source, &commit)?;
                    (files, commit, name, source, None)
                }
                None => {
                    let reader = Reader::of(&call.services, Some(Asker::of(call)));
                    let read = fetch(&reader, &source, is_preview).await?;
                    (read.files, read.commit, name, source, Some(read.room))
                }
            }
        }
    };
    if let Some(folder) = source.folder.as_ref().filter(|_| files.is_empty()) {
        let why = format!("Plugin subdirectory \"{folder}\" not found");
        return Err(Failure::new(why));
    }
    let services = call.services.clone();
    let plugin = aside(move || {
        // What was read is in memory until it is parsed.
        let _room = repository;
        parse(&services.contract, files, commit, name.as_deref())
    });
    Ok(Loaded {
        plugin: plugin.await?,
        source,
    })
}
