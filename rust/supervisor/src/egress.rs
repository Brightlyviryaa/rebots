//! Whether computers may reach the Docker host, its network and cloud metadata. The host's
//! firewall enforces it (`infra/compose/restrict-computer-egress.sh`); the supervisor only names
//! the interfaces and checks that the rules are there before the first restricted computer starts.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::Level;
use serde_json::json;
use tokio::time::Instant;

use crate::app::{App, Job};
use crate::computer::{items, text};
use crate::settings::{EgressSetting, ScreenNetwork};

/// The host's firewall service can restore the rules after a supervisor that started with it, so
/// `auto` looks again.
const RECHECK: Duration = Duration::from_secs(60);
const PROBE_LIMIT: Duration = Duration::from_secs(60);
const PROBE_NETWORK: &str = "rakazo-egress-probe";
/// Matches the rules' `rakazo-c+` interfaces.
const PROBE_BRIDGE: &str = "rakazo-cprobe";
/// 22 is open or allowed on most servers and 1 is closed nearly everywhere: either one answering
/// shows that the host takes connections from computers.
const PROBE_PORTS: [u16; 2] = [22, 1];
const HOST_REACHABLE: i64 = 3;
const METADATA_REACHABLE: i64 = 4;
const DNS_UNREACHABLE: i64 = 5;
const NOT_ENFORCED: &str = "SANDBOX_COMPUTER_EGRESS=restricted is not enforced on this Docker host: run infra/compose/restrict-computer-egress.sh on the host, or set SANDBOX_COMPUTER_EGRESS=open (see docs/self-host-docker-computers.md)";
/// A finished check that shows the rules are missing. Only this lets `auto` stay open.
const RULES_MISSING: &str = "EgressNotEnforced";
/// A finished check that found the rules but no configured DNS server answering.
const DNS_SILENT: &str = "EgressDnsUnreachable";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Pending,
    Verified,
    Missing,
    Failed,
}

struct State {
    restricted: bool,
    found: Found,
    /// When the rules were last found missing while `auto` runs open.
    missing_at: Option<Instant>,
    check: Option<Job>,
}

pub struct Egress {
    setting: EgressSetting,
    state: Mutex<State>,
}

fn missing(reason: &str) -> Failure {
    Failure::named(RULES_MISSING, format!("{NOT_ENFORCED} ({reason})"))
}

/// What the probe runs. It exits with 0 only when the host's ports all timed out, the metadata
/// address took no connection, and one configured IPv4 DNS server answered.
fn script(gateway: &str, dns: &[String]) -> String {
    let mut lines: Vec<String> = PROBE_PORTS
        .iter()
        .map(|port| format!("timeout 2 bash -c 'exec 3<>/dev/tcp/{gateway}/{port}' 2>/dev/null; [ $? -eq 124 ] || exit {HOST_REACHABLE}"))
        .collect();
    lines.push(format!("timeout 2 bash -c 'exec 3<>/dev/tcp/169.254.169.254/80' 2>/dev/null && exit {METADATA_REACHABLE}"));
    // Asks for example.com with the ID "RK", which an answer repeats. Docker forwards to the first
    // three servers, and each gets two tries so one lost packet does not fail a start.
    let ipv4 = |server: &&String| server.parse::<std::net::Ipv4Addr>().is_ok();
    let servers: Vec<&String> = dns.iter().take(3).filter(ipv4).collect();
    for server in &servers {
        lines.push(format!(
            r#"for _ in 1 2; do timeout 3 bash -c 'exec 3<>/dev/udp/$0/53 && printf "RK\1\0\0\1\0\0\0\0\0\0\7example\3com\0\0\1\0\1" >&3 && [ "$(head -c2 <&3)" = RK ]' {server} 2>/dev/null && exit 0; done"#
        ));
    }
    lines.push(if servers.is_empty() {
        "exit 0".into()
    } else {
        format!("exit {DNS_UNREACHABLE}")
    });
    lines.join("\n")
}

impl Egress {
    pub fn new(setting: EgressSetting) -> Self {
        Self {
            setting,
            state: Mutex::new(State {
                restricted: setting == EgressSetting::Restricted,
                found: Found::Pending,
                missing_at: None,
                check: None,
            }),
        }
    }

    pub fn is_restricted(&self) -> bool {
        hold(&self.state).restricted
    }

    pub fn is_checked(&self, network: ScreenNetwork) -> bool {
        network != ScreenNetwork::Internal && self.setting != EgressSetting::Open
    }

    pub fn report(&self, network: ScreenNetwork) -> String {
        let rules = "Run infra/compose/restrict-computer-egress.sh on a supported Docker host.";
        let told = if network == ScreenNetwork::Internal {
            "Computers use a shared network. Per-computer egress is not verified.".into()
        } else if self.setting == EgressSetting::Open {
            "Open egress. Computers may reach the host, LAN and cloud metadata.".into()
        } else {
            match hold(&self.state).found {
                Found::Pending => "Waiting for the host firewall check.".into(),
                Found::Verified => {
                    "Restricted egress. The supervisor verified the host firewall rules.".into()
                }
                Found::Missing if self.setting == EgressSetting::Auto => format!(
                    "Open egress fallback. Computers may reach the host, LAN and cloud metadata.\n{rules} Set SANDBOX_COMPUTER_EGRESS=restricted and recreate the supervisor to require the rules."
                ),
                Found::Missing => format!(
                    "Computer starts are blocked because the host firewall rules could not be verified.\n{rules}"
                ),
                Found::Failed => "Egress check failed. See the supervisor logs for details.".into(),
            }
        };
        format!("SANDBOX_COMPUTER_EGRESS={}\n{told}\n", self.setting.name())
    }
}

impl App {
    /// Makes sure the image exists and, unless egress is open, that the host's rules do.
    pub async fn ensure_egress(self: &Arc<Self>) -> Result<(), Failure> {
        let checked = self.egress.is_checked(self.screen_network());
        let image = self.ensure_image().await;
        let check = {
            let mut state = hold(&self.egress.state);
            if let Err(error) = image {
                if checked && state.check.is_none() {
                    state.found = Found::Failed;
                }
                return Err(error);
            }
            if !checked {
                return Ok(());
            }
            let due = state.missing_at.is_some_and(|at| at.elapsed() >= RECHECK);
            if due && state.found == Found::Missing {
                state.check = None;
            }
            match &state.check {
                Some(check) => check.clone(),
                None => {
                    state.found = Found::Pending;
                    let app = self.clone();
                    let check = Self::job(async move { app.check_egress().await });
                    state.check.insert(check).clone()
                }
            }
        };
        check.await
    }

    async fn check_egress(&self) -> Result<(), Failure> {
        let result = self.probe().await;
        let mut state = hold(&self.egress.state);
        let Err(error) = result else {
            state.restricted = true;
            state.found = Found::Verified;
            drop(state);
            self.log.info("restricted computer egress verified", &[]);
            return Ok(());
        };
        let (missing, silent) = (error.is(RULES_MISSING), error.is(DNS_SILENT));
        let before = state.missing_at;
        // A repeated check that could not finish keeps the open fallback. One that found the rules
        // but no DNS server fails the start, as a first check would.
        let fallback = missing || (before.is_some() && !silent);
        if self.egress.setting == EgressSetting::Auto && fallback {
            state.found = Found::Missing;
            state.missing_at = Some(Instant::now());
            drop(state);
            if before.is_none() {
                let message = "computer egress is open: the host firewall rules are not installed";
                self.log.emit(Level::Warn, message, Some(&error), &[]);
            } else if !missing {
                let message = "computer egress re-check failed; egress stays open";
                self.log.error(message, &error, &[]);
            }
            return Ok(());
        }
        state.found = if missing {
            Found::Missing
        } else {
            Found::Failed
        };
        if silent {
            state.missing_at = None;
        }
        // Only success is kept, so installing the rules needs no restart.
        state.check = None;
        Err(error)
    }

    /// Lets a throwaway container on a computer bridge try to reach the host and cloud metadata.
    async fn probe(&self) -> Result<(), Failure> {
        let labels = json!({ "rakazo.egressProbe": "true" });
        let options = json!({
            "Name": PROBE_NETWORK,
            "Driver": "bridge",
            "CheckDuplicate": true,
            "Labels": labels,
            "Options": { "com.docker.network.bridge.name": PROBE_BRIDGE },
        });
        if let Err(error) = self.docker.create_network(&options).await
            && !error.message.to_lowercase().contains("already exists")
        {
            return Err(error);
        }
        let mut container = None;
        let result = self.probe_from(&mut container).await;
        if let Some(container) = container {
            let _ = self.docker.remove(&container, true).await;
        }
        let _ = self.docker.remove_network(PROBE_NETWORK).await;
        result
    }

    async fn probe_from(&self, container: &mut Option<String>) -> Result<(), Failure> {
        let network = self.docker.network(PROBE_NETWORK).await?;
        let options = network.get("Options");
        let bridge = options.and_then(|options| options.get("com.docker.network.bridge.name"));
        if bridge.and_then(|bridge| bridge.as_str()) != Some(PROBE_BRIDGE) {
            return Err(missing("probe network lacks the named bridge"));
        }
        let gateway = items(&network, "/IPAM/Config")
            .iter()
            .filter_map(|config| text(config, "/Gateway"))
            .find(|gateway| gateway.contains('.'))
            .ok_or_else(|| missing("probe network has no IPv4 gateway"))?;
        let options = json!({
            "Image": self.settings.image,
            "Entrypoint": ["bash", "-c", script(gateway, &self.settings.dns)],
            "Cmd": [],
            "Labels": { "rakazo.egressProbe": "true" },
            "HostConfig": {
                "NetworkMode": PROBE_NETWORK,
                "CapDrop": ["ALL"],
                "SecurityOpt": ["no-new-privileges:true"],
                "ReadonlyRootfs": true,
                "Memory": 64 * 1024 * 1024,
                "PidsLimit": 32,
            },
        });
        let id = container.insert(self.docker.create_container(None, &options).await?);
        self.docker.start(id).await?;
        let code = match tokio::time::timeout(PROBE_LIMIT, self.docker.wait(id)).await {
            Ok(code) => code?,
            Err(_) => None,
        };
        match code {
            Some(0) => Ok(()),
            Some(HOST_REACHABLE) => Err(missing("a computer bridge reached the host")),
            Some(METADATA_REACHABLE) => {
                Err(missing("a computer bridge reached the metadata endpoint"))
            }
            Some(DNS_UNREACHABLE) => Err(Failure::named(
                DNS_SILENT,
                "No SANDBOX_COMPUTER_DNS server answered from a restricted computer network; set servers reachable from there, such as public resolvers (see docs/self-host-docker-computers.md)",
            )),
            other => {
                let exited = other.map_or("late".into(), |code| code.to_string());
                Err(Failure::new(format!(
                    "{NOT_ENFORCED} (egress probe exited {exited})"
                )))
            }
        }
    }
}
