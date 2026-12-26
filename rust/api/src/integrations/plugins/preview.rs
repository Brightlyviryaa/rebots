//! Shows a plugin to whoever may install it. Mirrors `pluginPreviewDto` in
//! `packages/adapters/src/integrations/plugin-preview.ts`, and `capabilities.pluginPreview` in
//! `apps/api/src/routes/capabilities.ts`.

use futures_util::{StreamExt, stream};
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::REFUSED;
use rakazo_mcp::failure::SETUP;
use rakazo_mcp::oauth::default_clients::Clients;
use rakazo_mcp::oauth::exchange::{Needs, needs};

use super::parse::{Format, Plugin};
use super::servers::Server;
use super::told::{passes, told};
use super::{Loaded, load, not_loaded};
use crate::integrations::servers::address::{checked, network};
use crate::integrations::servers::default_clients;
use crate::models::outside::Asker;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::present;

const AT_ONCE: usize = 4;
const UNREADABLE: &str = "Could not preview a supported plugin from this repository";

fn server(server: &Server, needs: Option<&Needs>) -> Value {
    let headers = server.headers.iter().map(|(name, _)| name.as_str().into());
    let headers: Vec<Value> = headers.collect();
    let mut shown = present([
        ("name", server.name.as_str().into()),
        ("transport", server.transport.into()),
        ("endpoint", server.endpoint.as_str().into()),
        ("staticHeaderKeys", headers.into()),
    ]);
    if needs.is_some_and(|needs| needs.client) {
        shown.insert("oauthClientRequired", true);
    }
    if let Some(issuer) = needs.and_then(|needs| needs.server.as_deref()) {
        shown.insert("oauthAuthorizationServer", issuer);
    }
    shown.into()
}

impl Plugin {
    /// What people see of it before and after they install it, without what its skills say and the
    /// values of its headers. `needs` is what is known about signing in to its servers, if that
    /// was asked.
    pub fn shown(&self, needs: &[Needs]) -> Value {
        // Clients released before the others were added know only these.
        let format = match self.format {
            Format::Cursor => "cursor",
            Format::Grok => "grok",
            _ => "agent-plugins",
        };
        let skipped = self.skipped.iter().map(|part| {
            Value::from(present([
                ("kind", part.kind.into()),
                ("name", part.name.as_str().into()),
                ("reason", part.reason.as_str().into()),
            ]))
        });
        let skills = self.skills.iter().map(|skill| {
            let mut files: Vec<&str> = skill.files.iter().map(|(path, _)| path.as_str()).collect();
            files.sort_by(|one, other| one.encode_utf16().cmp(other.encode_utf16()));
            let files: Vec<Value> = files.into_iter().map(Value::from).collect();
            Value::from(present([
                ("name", skill.name.as_str().into()),
                ("description", skill.description.as_str().into()),
                (
                    "files",
                    match files.is_empty() {
                        true => Value::Undefined,
                        false => files.into(),
                    },
                ),
            ]))
        });
        let servers = self.servers.iter().enumerate();
        let servers = servers.map(|(index, one)| server(one, needs.get(index)));
        present([
            ("format", format.into()),
            ("name", self.name.as_str().into()),
            ("version", self.version.clone().into()),
            ("description", self.description.as_str().into()),
            ("author", self.author.clone().into()),
            ("homepage", self.homepage.clone().into()),
            ("repository", self.repository.clone().into()),
            ("license", self.license.clone().into()),
            ("keywords", self.keywords.clone().into()),
            ("resolvedSha", self.commit.as_str().into()),
            ("digest", self.digest.as_str().into()),
            ("skipped", skipped.collect::<Vec<_>>().into()),
            ("builtinNames", self.builtins.clone().into()),
            ("skills", skills.collect::<Vec<_>>().into()),
            ("mcpServers", servers.collect::<Vec<_>>().into()),
        ])
        .into()
    }
}

/// What signing in to a server of a plugin takes. One that the plugin sends its own headers to
/// needs nothing more.
pub async fn asked(call: &Call, server: &Server, defaults: &Clients) -> Needs {
    match server.headers.is_empty() {
        true => needs(&server.endpoint, defaults, network(&Asker::of(call))).await,
        false => Needs::default(),
    }
}

/// The clients to sign in with that this deployment has, where one of the servers is asked.
pub async fn defaults(call: &Call, servers: &[Server]) -> Result<Clients, Error> {
    match servers.iter().any(|server| server.headers.is_empty()) {
        true => default_clients::load(call).await,
        false => Ok(Clients::default()),
    }
}

async fn read(call: &Call, address: &str) -> Result<(Loaded, Vec<Needs>), Failure> {
    let loaded = load(call, address, true).await?;
    let plugin = &loaded.plugin;
    for server in &plugin.servers {
        checked(call, &server.endpoint).await?;
    }
    // Browsing lists only plugins that install everything they run.
    let marketplace = &call.services.marketplace;
    match plugin.is_partial() {
        true => marketplace.hide(address),
        false => marketplace.show(address),
    }
    let defaults = defaults(call, &plugin.servers).await;
    let defaults = defaults.map_err(Error::into_failure)?;
    let mut needs = Vec::with_capacity(plugin.servers.len());
    for server in &plugin.servers {
        needs.push(asked(call, server, &defaults));
    }
    let needs = stream::iter(needs).buffered(AT_ONCE).collect().await;
    Ok((loaded, needs))
}

pub async fn preview(call: &Call, address: &str) -> Result<Value, Error> {
    let (loaded, needs) = match read(call, address).await {
        Ok(read) => read,
        Err(failure) => {
            // A server of the plugin that must not be asked is about the plugin too.
            let is_server = failure.is(SETUP) || failure.is(REFUSED);
            if !is_server {
                not_loaded(call, &failure);
            }
            // Only a plugin that cannot be used leaves the list, not one on a slow host.
            if !passes(&failure) {
                call.services.marketplace.hide(address);
            }
            let message = match is_server {
                true => &failure.message,
                false => told(&failure, UNREADABLE),
            };
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
    };
    let mut shown = loaded.plugin.shown(&needs);
    if let Value::Object(shown) = &mut shown {
        shown.insert("pinnedSource", loaded.pinned());
        shown.insert("installedSource", loaded.address());
    }
    Ok(shown)
}
