//! Which servers of an import are apps that a provider connects, so that they need no server.
//! Mirrors `apps/api/src/bots/agent-import-apps.ts`.

use std::collections::HashSet;

use rakazo_connectors::App;
use rakazo_core::js::trim;
use rakazo_mcp::settings::Reached;
use tokio::time::Instant;

use super::build::Server;
use crate::integrations::apps::of_preset;
use crate::integrations::connections::{Id, catalog};
use crate::integrations::presets::{Preset, at};
use crate::integrations::servers::create::Config;
use crate::onboarding::LISTING;
use crate::rpc::Call;

/// What this server offers by name where the imported one is just that, without a key of its own.
pub fn preset(config: &Config) -> Option<&'static Preset> {
    let headers = match &config.settings.reached {
        Reached::At { headers, .. } => headers,
        Reached::With { .. } => return None,
    };
    let has_key = headers.values().any(|value| {
        let text = value.as_str().unwrap_or_default();
        !trim(text).is_empty()
    });
    at(config.settings.endpoint()).filter(|_| !has_key)
}

/// Whether someone signs in to the server in a browser.
pub fn needs_sign_in(config: &Config) -> bool {
    preset(config).is_some_and(|preset| preset.sign_in && preset.device_flow.is_none())
}

/// The apps that some of the servers are, each once, and the servers that are none. Providers are
/// asked only where that can be.
pub async fn split<'a>(call: &Call, servers: Vec<&'a Server>) -> (Vec<(Id, App)>, Vec<&'a Server>) {
    let presets: Vec<_> = servers
        .iter()
        .map(|server| preset(&server.config))
        .collect();
    if presets.iter().all(Option::is_none) {
        return (Vec::new(), servers);
    }
    let offered = catalog::of_all(call, Instant::now() + LISTING).await;
    let (mut apps, mut others) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for (server, preset) in servers.into_iter().zip(presets) {
        let app = preset.and_then(|preset| of_preset(&offered, preset, |(_, app)| app));
        match app {
            Some((id, app)) if seen.insert((id.name(), app.slug.to_lowercase())) => {
                apps.push((*id, app.clone()));
            }
            Some(_) => {}
            None => others.push(server),
        }
    }
    (apps, others)
}
