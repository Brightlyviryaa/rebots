//! Each bot's computer has its own Docker network, so computers cannot reach one another. The
//! supervisor and the web containers of its Compose project join them to reach the screens.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::{join_all, try_join_all};
use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use rakazo_core::locks::{KeyedGuard, KeyedLocks, hold};
use rakazo_core::logging::Level;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::app::App;
use crate::computer::create::api_at_least;
use crate::computer::names::{NETWORK_PREFIX, network_names, network_owner};
use crate::computer::{
    bridge_name, container_name, endpoint, is_running, items, label, network_name, network_of,
    started_at, text,
};
use crate::docker::Docker;
use crate::settings::ScreenNetwork;

const CREATE_ATTEMPTS: u32 = 5;
const WATCH_RETRY_MS: u32 = 5_000;
const BRIDGE_OPTION: &str = "com.docker.network.bridge.name";

/// Docker Desktop publishes the web port to the address the web container has when it starts, which
/// can be its address on a computer network. Removing that network later leaves the port dead. So a
/// web container never keeps computer networks across a start: it leaves them, restarts once, and
/// joins those of running computers again.
#[derive(Default)]
pub struct Peers {
    /// Held by whatever changes a web container's networks.
    locks: KeyedLocks,
    starts: Mutex<HashMap<String, PeerStart>>,
    /// Ends the current watch, so that the next one looks at every web container again and retries
    /// what failed: no other start may come.
    rescan: Mutex<Option<mpsc::Sender<Failure>>>,
    /// Docker's address allocator fails when two networks are created at once.
    creating: tokio::sync::Mutex<()>,
    api_version: Mutex<Option<String>>,
}

#[derive(Default)]
struct PeerStart {
    /// A start known to have begun on no computer network.
    clean: Option<String>,
    /// A start that left these computer networks and was not yet replaced by a restart.
    pending: Option<(String, Vec<String>)>,
}

fn says(error: &Failure, parts: &[&str]) -> bool {
    let message = error.message.to_lowercase();
    parts.iter().any(|part| message.contains(part))
}

fn unless(done: Result<(), Failure>, excused: impl Fn(&Failure) -> bool) -> Result<(), Failure> {
    done.or_else(|error| if excused(&error) { Ok(()) } else { Err(error) })
}

fn not_connected(error: &Failure) -> bool {
    error.status == Some(404) || says(error, &["not connected", "not found", "no such"])
}

fn joined_already(error: &Failure) -> bool {
    says(error, &["already exists", "already connected"])
}

fn exists_already(error: &Failure) -> bool {
    says(error, &["already exists"])
}

/// Older daemons say "fully subnetted", newer ones name the IPv4 pool.
fn no_addresses_left(error: &Failure) -> bool {
    says(
        error,
        &[
            "fully subnetted",
            "available, non-overlapping ipv4 address pool",
        ],
    )
}

fn members(network: &Value) -> impl Iterator<Item = &String> {
    let containers = network.get("Containers").and_then(Value::as_object);
    containers.into_iter().flat_map(Map::keys)
}

fn ids(containers: &[Value]) -> impl Iterator<Item = &str> {
    containers.iter().filter_map(|item| text(item, "/Id"))
}

/// Labels of the web containers in the supervisor's Compose project.
fn web_labels(own: &Value) -> Option<[String; 2]> {
    let project = label(own, "com.docker.compose.project").filter(|name| !name.is_empty())?;
    Some([
        format!("com.docker.compose.project={project}"),
        "com.docker.compose.service=web".into(),
    ])
}

fn has_named_bridge(network: &Value, bot: &str) -> bool {
    let options = network.get("Options");
    let bridge = options.and_then(|options| options.get(BRIDGE_OPTION)?.as_str());
    bridge == Some(&bridge_name(bot))
}

/// How a computer's network is made. IPv6 comes only with open egress: the host's rules and the
/// check of them cover IPv4 only.
fn network_options(
    bot: &str,
    owner: &str,
    restricted: bool,
    ipv6: bool,
    subnet: Option<&str>,
) -> Value {
    let mut options = Map::new();
    options.insert("Name".into(), network_name(bot).into());
    options.insert("Driver".into(), "bridge".into());
    options.insert("CheckDuplicate".into(), true.into());
    if ipv6 && !restricted {
        options.insert("EnableIPv6".into(), true.into());
    }
    if let Some(subnet) = subnet {
        options.insert("IPAM".into(), json!({ "Config": [{ "Subnet": subnet }] }));
    }
    let labels = json!({ "rakazo.computerOwner": owner, "rakazo.botId": bot });
    options.insert("Labels".into(), labels);
    if restricted {
        options.insert("Options".into(), json!({ BRIDGE_OPTION: bridge_name(bot) }));
    }
    options.into()
}

/// A missing network is nothing; any other failure is one, so that a brief outage does not replace
/// a healthy computer.
pub async fn present_network(docker: &Docker, name: &str) -> Result<Option<Value>, Failure> {
    match docker.network(name).await {
        Ok(network) => Ok(Some(network)),
        Err(error)
            if error.status == Some(404) || says(&error, &["no such network", "not found"]) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Tries again at once while Docker says that networks overlap.
async fn retried<T, F>(overlap: &str, attempt: impl Fn() -> F) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let mut left = CREATE_ATTEMPTS;
    loop {
        left -= 1;
        match attempt().await {
            Err(error) if left > 0 && says(&error, &[overlap]) => {}
            done => return done,
        }
    }
}

struct ScreenPeers {
    web: HashSet<String>,
    all: HashSet<String>,
}

impl App {
    /// The network a new computer joins.
    pub fn computer_network(
        &self,
        bot: &str,
        own: Option<&Value>,
    ) -> Result<Option<String>, Failure> {
        match self.screen_network() {
            // The supervisor runs in this shared network and reaches the computers by address.
            ScreenNetwork::Internal => Ok(own.and_then(|own| {
                let networks = own.pointer("/NetworkSettings/Networks")?.as_object()?;
                networks.keys().next().cloned()
            })),
            ScreenNetwork::Isolated if own.is_none() => Err(Failure::new(
                "isolated Compose screens require a containerized supervisor",
            )),
            _ => Ok(Some(network_name(bot))),
        }
    }

    /// Joins a computer's network again. A recreated supervisor container is on the Compose network
    /// only, and nothing else brings it back to computers that already run.
    pub async fn rejoin_network(self: &Arc<Self>, info: &Value) -> Result<(), Failure> {
        if self.screen_network() != ScreenNetwork::Isolated {
            return Ok(());
        }
        let own = self.own_container().await;
        match own.as_deref().zip(network_of(info)) {
            Some((own, network)) if !network.is_empty() => self.join_peers(network, own).await,
            _ => Ok(()),
        }
    }

    async fn web_ids(&self, own: &Value) -> Result<HashSet<String>, Failure> {
        let Some(labels) = web_labels(own) else {
            return Ok(HashSet::new());
        };
        let filters = json!({ "label": labels });
        let containers = self.docker.containers(true, &filters).await?;
        Ok(ids(&containers).map(str::to_owned).collect())
    }

    async fn peer_options(&self, container: &str) -> Value {
        let known = hold(&self.peers.api_version).clone();
        let version = match known {
            Some(version) => version,
            None => match self.docker.api_version().await {
                Ok(version) if !version.is_empty() => {
                    *hold(&self.peers.api_version) = Some(version.clone());
                    version
                }
                // Without a known version the join leaves out what older daemons refuse.
                _ => String::new(),
            },
        };
        if api_at_least(&version, (1, 48)) {
            json!({ "Container": container, "EndpointConfig": { "GwPriority": -1 } })
        } else {
            json!({ "Container": container })
        }
    }

    async fn join_peer(&self, network: &str, container: &str) -> Result<(), Failure> {
        let options = self.peer_options(container).await;
        unless(self.docker.connect(network, &options).await, joined_already)
    }

    async fn join_peers(self: &Arc<Self>, network: &str, own: &Value) -> Result<(), Failure> {
        let web = self.web_ids(own).await?;
        // A repair under way can still take a web container off this network.
        join_all(web.iter().map(|id| self.peers.locks.settled(id))).await;
        let info = self.docker.network(network).await?;
        let joined: HashSet<&String> = members(&info).collect();
        let own = text(own, "/Id").map(str::to_owned);
        let peers: HashSet<&String> = own.iter().chain(&web).collect();
        let missing = peers.difference(&joined).map(|id| async {
            let _turn = match web.contains(*id) {
                true => Some(self.peers.locks.lock(id).await),
                false => None,
            };
            self.join_peer(network, id).await
        });
        try_join_all(missing).await.map(drop)
    }

    /// Moves a web container that may have started on computer networks off them.
    async fn repair_web_peer(self: &Arc<Self>, id: &str) -> Result<(), Failure> {
        let turn = self.peers.locks.lock(id).await;
        self.move_off_networks(id, &turn).await
    }

    /// The caller holds the container's lock.
    async fn move_off_networks(
        self: &Arc<Self>,
        id: &str,
        _turn: &KeyedGuard,
    ) -> Result<(), Failure> {
        let moved = self.move_start(id).await;
        if let Err(error) = &moved
            && let Some(rescan) = &*hold(&self.peers.rescan)
        {
            // One waiting already asks for the same.
            let _ = rescan.try_send(error.clone());
        }
        moved
    }

    async fn move_start(self: &Arc<Self>, id: &str) -> Result<(), Failure> {
        let info = match self.docker.container(id).await {
            Err(error) if error.status == Some(404) => None,
            info => Some(info?),
        };
        let running = info.as_ref().filter(|info| is_running(info));
        let Some((info, started)) = running.and_then(|info| Some((info, started_at(info)?))) else {
            // A stopped container's next start is told as an event.
            hold(&self.peers.starts).remove(id);
            return Ok(());
        };
        let left = {
            let mut starts = hold(&self.peers.starts);
            let start = starts.entry(id.to_owned()).or_default();
            start.pending = start.pending.take().filter(|(of, _)| of == started);
            if start.pending.is_none() && start.clean.as_deref() == Some(started) {
                return Ok(());
            }
            start.pending.clone().map(|(_, networks)| networks)
        };
        let joined = self.computer_networks_of(info).await?;
        if joined.is_empty() && left.is_none() {
            self.start_is_clean(id, Some(started));
            return Ok(());
        }
        let mut networks = left.unwrap_or_default();
        for name in &joined {
            if !networks.contains(name) {
                networks.push(name.clone());
            }
        }
        {
            let mut starts = hold(&self.peers.starts);
            let start = starts.entry(id.to_owned()).or_default();
            start.pending = Some((started.to_owned(), networks.clone()));
        }
        for name in &joined {
            let left = self.docker.disconnect(name, id, false).await;
            unless(left, not_connected)?;
        }
        self.docker.restart(id).await?;
        self.start_is_clean(id, None);
        let restarted = self.docker.container(id).await?;
        self.start_is_clean(id, started_at(&restarted));
        // An open screen keeps its address across the restart, so no request would bring its route
        // back.
        for name in &networks {
            if let Err(error) = self.rejoin_running(id, name).await {
                let message = "web container network rejoin failed";
                self.log.error(message, &error, &[]);
            }
        }
        Ok(())
    }

    fn start_is_clean(&self, id: &str, started: Option<&str>) {
        let start = PeerStart {
            clean: started.map(str::to_owned),
            pending: None,
        };
        hold(&self.peers.starts).insert(id.to_owned(), start);
    }

    /// Joins a network again when a computer still runs on it.
    async fn rejoin_running(&self, id: &str, network: &str) -> Result<(), Failure> {
        let filters = json!({ "network": [network], "label": ["rakazo.botId"] });
        if self.docker.containers(false, &filters).await?.is_empty() {
            return Ok(());
        }
        self.join_peer(network, id).await
    }

    /// Computer networks a container is on. Only the supervisor's own carry its label: a Compose
    /// project can have a name with the same start, and the web container needs that network.
    async fn computer_networks_of(&self, info: &Value) -> Result<Vec<String>, Failure> {
        let networks = info.pointer("/NetworkSettings/Networks");
        let names = networks.and_then(Value::as_object).into_iter();
        let named = names
            .flat_map(Map::keys)
            .filter(|name| name.starts_with(NETWORK_PREFIX));
        let checked = named.map(|name| async move {
            let network = present_network(&self.docker, name).await?;
            let labels = network.as_ref().and_then(|network| network.get("Labels"));
            let bot = labels.and_then(|labels| labels.get("rakazo.botId")?.as_str());
            let is_own = bot.is_some_and(|bot| !bot.is_empty());
            Ok::<_, Failure>(is_own.then(|| name.clone()))
        });
        Ok(try_join_all(checked).await?.into_iter().flatten().collect())
    }

    /// Follows the starts of web containers until Docker ends the stream. First looks at those
    /// already running, for starts nobody watched and restarts that failed.
    async fn follow_web_peers(self: &Arc<Self>, labels: &[String]) -> Result<(), Failure> {
        let filters = json!({ "type": ["container"], "event": ["start"], "label": labels });
        let mut events = self.docker.events(&filters).await?;
        let (rescan, mut rescans) = mpsc::channel(1);
        *hold(&self.peers.rescan) = Some(rescan);
        let repair = |id: String| {
            let app = self.clone();
            async move {
                if let Err(error) = app.repair_web_peer(&id).await {
                    let message = "web container network repair failed";
                    app.log.error(message, &error, &[]);
                }
            }
        };
        let running = self
            .docker
            .containers(false, &json!({ "label": labels }))
            .await?;
        join_all(ids(&running).map(|id| repair(id.to_owned()))).await;
        loop {
            let line = tokio::select! {
                biased;
                Some(error) = rescans.recv() => return Err(error),
                line = events.next(None) => line?.flatten(),
            };
            let Some(line) = line else {
                return Ok(());
            };
            let event = parse_json(&String::from_utf8_lossy(&line))?;
            if let Some(id) = text(&event, "/Actor/ID").filter(|id| !id.is_empty()) {
                Self::spawn(repair(id.to_owned()));
            }
        }
    }

    pub async fn watch_web_peers(self: Arc<Self>) {
        if self.screen_network() != ScreenNetwork::Isolated || self.settings.hostname.is_none() {
            return;
        }
        loop {
            let own = self.own_container().await;
            // A supervisor that Compose did not start has no web container to watch.
            let labels = own.as_deref().map(web_labels);
            let watched = match labels {
                Some(None) => return,
                Some(Some(labels)) => self.follow_web_peers(&labels).await,
                None => Err(Failure::new("could not inspect the supervisor container")),
            };
            *hold(&self.peers.rescan) = None;
            let mut wait = Duration::from_millis(WATCH_RETRY_MS.into());
            if let Err(error) = watched {
                self.log
                    .error("web container start watch failed", &error, &[]);
                // Between half of the wait and all of it, so processes that failed together do not
                // come back together.
                let [random, ..] = *uuid::Uuid::new_v4().as_bytes();
                wait -= wait / 2 * u32::from(random) / 255;
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Puts a stopped computer back on its network, made again when a stop gave it back. False means
    /// that Docker cannot attach this container, so the caller replaces it.
    pub async fn reconnect_computer(
        self: &Arc<Self>,
        id: &str,
        bot: &str,
        owner: &str,
        stale: bool,
    ) -> Result<bool, Failure> {
        self.ensure_network(bot, owner).await?;
        let name = network_name(bot);
        if stale {
            // One that stays would make the join below look impossible.
            let left = self.docker.disconnect(&name, id, true).await;
            unless(left, not_connected)?;
        }
        let options = json!({ "Container": id });
        let Err(error) = self.docker.connect(&name, &options).await else {
            return Ok(true);
        };
        let impossible = matches!(error.status, Some(404 | 409))
            || says(&error, &["not found", "no such"])
            || joined_already(&error);
        if !impossible {
            return Err(error);
        }
        let message = "computer network reconnect failed";
        self.log.error(message, &error, &[]);
        Ok(false)
    }

    /// Removes networks whose computer is gone. Other installs on this Docker host name theirs the
    /// same way, so only networks with this install's label count.
    pub async fn reclaim_idle_networks(self: Arc<Self>) {
        if self.screen_network() == ScreenNetwork::Internal {
            return;
        }
        let failed = "computer network reclaim failed";
        let own = self.own_container().await;
        let owner = network_owner(&self.settings.data_dir, own.as_deref());
        let filters = json!({ "label": [format!("rakazo.computerOwner={owner}")] });
        let networks = match self.docker.networks(&filters).await {
            Ok(networks) => networks,
            Err(error) => return self.log.error(failed, &error, &[]),
        };
        for network in networks {
            let bot = network
                .get("Labels")
                .and_then(|labels| labels.get("rakazo.botId"));
            let bot = bot.and_then(Value::as_str).filter(|bot| !bot.is_empty());
            let Some(bot) = bot.filter(|bot| text(&network, "/Name") == Some(&network_name(bot)))
            else {
                continue;
            };
            let _turn = self.bots.lock(bot).await;
            let removed = self.remove_unused_network(&network_name(bot), None).await;
            if let Err(error) = removed {
                self.log.error(failed, &error, &[]);
            }
        }
    }

    async fn screen_peers(&self) -> Result<ScreenPeers, Failure> {
        let own = match self.screen_network() {
            ScreenNetwork::Isolated => self.own_container().await,
            _ => None,
        };
        let web = match &own {
            Some(own) => self.web_ids(own).await?,
            None => HashSet::new(),
        };
        let mut all = web.clone();
        all.extend(
            own.as_deref()
                .and_then(|own| Some(text(own, "/Id")?.to_owned())),
        );
        Ok(ScreenPeers { web, all })
    }

    /// Removes a network that only screen peers and the given stopped computer use. Each of them
    /// leaves first: a stopped container that still names a removed network cannot start again.
    pub async fn remove_unused_network(
        self: &Arc<Self>,
        name: &str,
        computer: Option<&str>,
    ) -> Result<(), Failure> {
        // An inspected network lists running containers only.
        let filters = json!({ "network": [name] });
        let users = self.docker.containers(true, &filters).await?;
        let peers = self.screen_peers().await?;
        let mut users: Vec<&str> = ids(&users).collect();
        if users
            .iter()
            .any(|id| Some(*id) != computer && !peers.all.contains(*id))
        {
            return Ok(());
        }
        // The computer first: it must be able to join again when it resumes.
        users.sort_by_key(|id| Some(*id) != computer);
        for id in users {
            let turn = match peers.web.contains(id) {
                true => Some(self.peers.locks.lock(id).await),
                false => None,
            };
            // Leaving would hide that its port needs publishing again, so it restarts first.
            if let Some(turn) = &turn
                && let Err(error) = self.move_off_networks(id, turn).await
            {
                let owed = hold(&self.peers.starts)
                    .get(id)
                    .is_some_and(|start| start.pending.is_some());
                if !owed {
                    return Err(error);
                }
                // The watch retries a restart that is still owed, so the network can go.
                let message = "web container network repair failed";
                self.log.error(message, &error, &[]);
            }
            let left = self.docker.disconnect(name, id, false).await;
            unless(left, not_connected)?;
        }
        // Refused while someone is on it, such as a peer that joined again meanwhile.
        let removed = self.docker.remove_network(name).await;
        unless(removed, |error| says(error, &["active endpoints"]))
    }

    /// Gives a stopped computer's network back to Docker. The caller holds the bot's lock.
    pub async fn reclaim_network(self: &Arc<Self>, id: &str, bot: &str) -> Result<(), Failure> {
        let name = network_name(bot);
        let info = self.docker.container(id).await?;
        if is_running(&info) || present_network(&self.docker, &name).await?.is_none() {
            return Ok(());
        }
        let id = text(&info, "/Id").unwrap_or(id);
        self.remove_unused_network(&name, Some(id)).await
    }

    /// Makes sure a bot's network exists, and returns the ID of one created here.
    pub async fn ensure_network(
        self: &Arc<Self>,
        bot: &str,
        owner: &str,
    ) -> Result<Option<String>, Failure> {
        match self.ensure_network_with(bot, owner, true).await {
            // A daemon that cannot make a network with IPv6 still gets one without. Other errors are
            // told, so the next start tries IPv6 again.
            Err(error) if says(&error, &["ipv6", "ip6tables"]) => {
                let message = "computer network without IPv6, using IPv4 only";
                self.log.emit(Level::Warn, message, Some(&error), &[]);
                self.ensure_network_with(bot, owner, false).await
            }
            done => done,
        }
    }

    async fn ensure_network_with(
        &self,
        bot: &str,
        owner: &str,
        ipv6: bool,
    ) -> Result<Option<String>, Failure> {
        match self.create_network(bot, owner, ipv6).await {
            Ok(id) => Ok(Some(id)),
            Err(error) if exists_already(&error) => {
                if self.egress.is_restricted() {
                    self.rekey_network(bot, owner).await?;
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Docker's own address pools hold about 31 networks for the whole host. Once they are used up,
    /// the network takes a subnet from `SANDBOX_COMPUTER_SUBNETS`.
    async fn create_network(&self, bot: &str, owner: &str, ipv6: bool) -> Result<String, Failure> {
        let _turn = self.peers.creating.lock().await;
        let restricted = self.egress.is_restricted();
        let options = |subnet: Option<&str>| network_options(bot, owner, restricted, ipv6, subnet);
        // Another process on the host can still race Docker's allocator.
        let made = retried("pool overlaps", async || {
            self.docker.create_network(&options(None)).await
        });
        match made.await {
            Err(error) if no_addresses_left(&error) => {}
            done => return done,
        }
        retried("overlap", async || {
            let networks = self.docker.networks(&Value::Null).await?;
            let used = networks.iter().flat_map(|network| {
                let configs = items(network, "/IPAM/Config").iter();
                configs.filter_map(|config| text(config, "/Subnet"))
            });
            let subnet = self.settings.subnets.free_subnet(used).ok_or_else(|| {
                Failure::new(
                    "No address space left for another computer network: every subnet in SANDBOX_COMPUTER_SUBNETS is taken. Set a larger range (see docs/self-host-docker-computers.md)",
                )
            })?;
            self.docker.create_network(&options(Some(&subnet))).await
        })
        .await
    }

    /// Replaces a network made while egress was open: the host's rules match only the named bridge.
    /// Callers attach the computer afterwards, and the peers join again when they need it.
    async fn rekey_network(&self, bot: &str, owner: &str) -> Result<(), Failure> {
        let name = network_name(bot);
        let info = self.docker.network(&name).await.ok();
        let named = |info: &Option<Value>| {
            let network = info.as_ref();
            network.is_some_and(|network| has_named_bridge(network, bot))
        };
        if let Some(info) = info.as_ref().filter(|info| !has_named_bridge(info, bot)) {
            for id in members(info) {
                let _ = self.docker.disconnect(&name, id, true).await;
            }
            if self.docker.remove_network(&name).await.is_err() {
                // The host's rules do not cover this network, so nothing may keep running on it.
                self.stop_bot_containers(members(info), bot).await;
                return Err(Failure::new(format!(
                    "cannot restrict egress: failed to replace unrestricted network {name}"
                )));
            }
        }
        if !named(&info) {
            let made = self.create_network(bot, owner, false).await.map(drop);
            unless(made, exists_already)?;
        }
        if named(&self.docker.network(&name).await.ok()) {
            return Ok(());
        }
        Err(Failure::new(format!(
            "cannot restrict egress: network {name} is missing the named bridge"
        )))
    }

    async fn stop_now(&self, id: &str) {
        if self.docker.stop(id, Some(1)).await.is_err() {
            let _ = self.docker.kill(id).await;
        }
    }

    async fn stop_bot_containers(&self, ids: impl Iterator<Item = &String>, bot: &str) {
        let stopped = join_all(ids.map(|id| async move {
            let info = self.docker.container(id).await.ok()?;
            if label(&info, "rakazo.botId") != Some(bot) {
                return None;
            }
            self.stop_now(id).await;
            Some(text(&info, "/Id").unwrap_or(id).to_owned())
        }))
        .await;
        // The computer's name does not depend on any of the above having worked.
        let name = container_name(bot);
        let named = self.docker.container(&name).await.ok();
        let named = named.as_ref().and_then(|named| text(named, "/Id"));
        if !stopped
            .iter()
            .flatten()
            .any(|id| Some(id.as_str()) == named)
        {
            self.stop_now(&name).await;
        }
    }

    /// Removes a deleted computer's network, also under the names older versions gave it.
    pub async fn remove_networks(self: &Arc<Self>, bot: &str) {
        let current = network_name(bot);
        for name in network_names(bot) {
            let Ok(info) = self.docker.network(&name).await else {
                continue;
            };
            if name == current {
                if let Err(error) = self.remove_unused_network(&name, None).await {
                    let message = "computer network reclaim failed";
                    self.log.error(message, &error, &[]);
                }
                continue;
            }
            // Two bots could share an old name.
            let mut only_own = true;
            for id in members(&info) {
                let member = self.docker.container(id).await.unwrap_or_default();
                if label(&member, "rakazo.botId") == Some(bot) {
                    let _ = self.docker.disconnect(&name, id, true).await;
                } else {
                    only_own = false;
                }
            }
            if !only_own {
                continue;
            }
            let left = self.docker.network(&name).await.unwrap_or_default();
            for id in members(&left) {
                let _ = self.docker.disconnect(&name, id, true).await;
            }
            let _ = self.docker.remove_network(&name).await;
        }
    }
}

/// A computer's place on its own network when it was inspected.
pub fn joined_network<'v>(info: &'v Value, network: &str) -> Option<&'v str> {
    text(endpoint(info, network)?, "/NetworkID")
}

pub fn bridge_is_named(network: Option<&Value>, bot: &str) -> bool {
    network.is_some_and(|network| has_named_bridge(network, bot))
}
