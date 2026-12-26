//! Where a tool server may be, and what this deployment runs itself. Mirrors
//! `assertMcpRemoteEndpoint` and `assertMcpStdioCommand` in
//! `apps/api/src/integrations/mcp-servers.ts`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::egress::Proxies;
use rakazo_core::failure::{self, Failure};
use rakazo_core::fetch::REFUSED;
use rakazo_core::js::{parse_number, safe_integer};
use rakazo_core::logging::inherit;
use rakazo_core::upstream::Trust;
use rakazo_mcp::address::inspect;
use rakazo_mcp::failure::{SETUP, setup};
use rakazo_mcp::network::Network;
use rakazo_mcp::oauth;
use rakazo_mcp::tools::Limits;
use url::Url;

use super::probe::Probes;
use crate::auth::admins::is_admin;
use crate::auth::audit;
use crate::models::outside::Asker;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What a name in an address has in it that gives a credential away, in small letters.
const CREDENTIALS: [&str; 6] = ["auth", "credential", "key", "password", "secret", "token"];
/// What is said of a server that runs as a command where none are run.
pub const NO_COMMANDS: &str = "Stdio MCP servers aren't available here";

/// How this deployment asks tool servers.
pub struct ToolServers {
    trust: Trust,
    proxies: Arc<Proxies>,
    allow_private: bool,
    pub limits: Limits,
    /// Whether a task waits to drop the sign-ins that nobody finishes.
    pub sweeps: AtomicBool,
    pub probes: Probes,
    /// How long one try to reach a server may take.
    pub longest: Duration,
}

impl ToolServers {
    pub fn from_env(env: Env, trust: Trust) -> Result<Self, String> {
        let time = |name: &str, usual: u64| {
            let given = env(name).and_then(|text| parse_number(&text));
            let given = given.and_then(safe_integer).filter(|given| *given > 0);
            let given = given.and_then(|given| u64::try_from(given).ok());
            Duration::from_millis(given.unwrap_or(usual))
        };
        Ok(Self {
            trust,
            proxies: Arc::new(Proxies::from_env(env)?),
            allow_private: env("MCP_ALLOW_PRIVATE_ENDPOINT").as_deref() == Some("true"),
            limits: Limits::from_env(env),
            sweeps: AtomicBool::new(false),
            probes: Probes::default(),
            longest: time("MCP_STDIO_INSTALL_TIMEOUT_MS", 180_000)
                + time("MCP_STDIO_STARTUP_TIMEOUT_MS", 30_000)
                + Duration::from_secs(30),
        })
    }
}

/// What a connection made for this member needs. A host that is not asked is recorded.
pub fn network(asker: &Asker) -> Network {
    let tools = &asker.services.outside.tools;
    let recorded = asker.clone();
    Network {
        trust: tools.trust.clone(),
        proxies: tools.proxies.clone(),
        allow_private: tools.allow_private,
        log: asker.services.log.clone(),
        refused: Arc::new(move |failure| {
            let (asker, failure) = (recorded.clone(), failure.clone());
            let tasks = asker.services.signals.tasks.clone();
            tasks.spawn(inherit(async move {
                let Asker {
                    services,
                    actor,
                    caller,
                } = &asker;
                audit::egress_refused(services, actor, caller, &failure).await;
            }));
        }),
    }
}

/// A failure as whoever asked reads it: in its own words where they can act on it.
pub fn told(failure: Failure) -> Error {
    let kind = match failure.kind {
        failure::Kind::Named(SETUP | REFUSED | oauth::REFUSED | oauth::MISMATCH) => {
            Kind::BadRequest
        }
        failure::Kind::Named(oauth::UNAVAILABLE) => Kind::ServiceUnavailable,
        _ => return failure.into(),
    };
    Error::upstream(ClientError::new(kind, failure.message.clone()), failure)
}

/// Refuses an address that this server must not ask, that no server has, or that shows a
/// credential to everyone who sees it.
pub async fn check(call: &Call, address: Option<&str>) -> Result<(), Error> {
    match address.filter(|address| !address.is_empty()) {
        Some(address) => checked(call, address).await.map_err(told),
        None => Ok(()),
    }
}

/// The same with the failure as it is.
pub async fn checked(call: &Call, address: &str) -> Result<(), Failure> {
    let network = network(&Asker::of(call));
    let url = inspect(address, &network).await.map_err(|failure| {
        let is_unknown = failure.code.as_deref() == Some("ENOTFOUND");
        match is_unknown {
            true => setup("Connector URL host could not be found").caused_by(failure),
            false => failure,
        }
    })?;
    match credential_in(&url) {
        Some(name) => {
            let message = format!("Put {name} in a header instead of the server URL");
            Err(setup(message))
        }
        None => Ok(()),
    }
}

/// The first part of an address's query that is named like a credential.
fn credential_in(url: &Url) -> Option<String> {
    let mut names = url.query_pairs().map(|(name, _)| name.into_owned());
    names.find(|name| {
        let name = name.to_ascii_lowercase();
        CREDENTIALS.iter().any(|part| name.contains(part))
    })
}

/// Whether a server that runs as a command is TypeScript's to handle: this deployment runs some,
/// which Rust cannot start yet.
pub fn runs_commands(services: &Services) -> bool {
    services.site.command_servers
}

/// Refuses adding a command, or passes it on where some are run.
pub fn check_command(call: &Call) -> Result<(), Error> {
    match runs_commands(&call.services) {
        true => Err(Error::Elsewhere),
        false => Err(ClientError::new(Kind::BadRequest, NO_COMMANDS).into()),
    }
}

/// Refuses anybody but an administrator changing a server that runs on this machine.
pub async fn check_command_admin(call: &Call) -> Result<(), Error> {
    if is_admin(call).await? {
        return Ok(());
    }
    let message = "Only admins can add local MCP servers";
    Err(ClientError::new(Kind::Forbidden, message).into())
}
