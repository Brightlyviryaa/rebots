//! Starts a bot's computer: resumes the one it has when nothing it was made with changed, and
//! makes a new one otherwise.

use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_core::paths;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::App;
use crate::check::{Checked, Object};
use crate::computer::create::{Home, NewComputer, compute_gpus_match, control_port_matches};
use crate::computer::gpu::{self, Gpu};
use crate::computer::locale::ComputerLocale;
use crate::computer::names::network_owner;
use crate::computer::{
    GID, UID, belongs_to, container_name, is_running, items, mounts, network_name, network_of,
    proxy, text,
};
use crate::home;
use crate::networks::{bridge_is_named, joined_network, present_network};
use crate::settings::ScreenNetwork;

pub struct Asked {
    pub bot: String,
    pub space: String,
    home: String,
    locale: ComputerLocale,
}

pub enum Started {
    Resumed {
        id: String,
        started: bool,
    },
    Created {
        id: String,
    },
    /// The Space has as many computers as it may.
    Refused {
        limit: u64,
    },
}

/// What the computer has to be made with now.
struct Wanted {
    gpu: Option<Gpu>,
    network: Option<String>,
    owner: String,
    home: Home,
    user: String,
}

impl Asked {
    pub fn parse(body: &Value) -> Checked<Self> {
        let body = Object::of(body)?;
        let named = |name| body.sized(name, 1, usize::MAX).map(str::to_owned);
        Ok(Self {
            bot: named("botId")?,
            home: named("homePath")?,
            space: named("spaceId")?,
            locale: ComputerLocale::resolve(
                body.maybe_sized("timezone", 0, 100)?,
                body.maybe_sized("language", 0, 100)?,
            ),
        })
    }
}

/// The user of this process, or the computer image's own when it is root.
fn own_user() -> (u32, u32) {
    match rustix::process::getuid().as_raw() {
        0 => (UID, GID),
        uid => (uid, rustix::process::getgid().as_raw()),
    }
}

impl App {
    async fn bot_container(&self, asked: &Asked) -> Result<Option<Value>, Failure> {
        // Either generation of the Space's label counts, so only the bot's is searched for.
        let filters = json!({ "label": [format!("rakazo.botId={}", asked.bot)] });
        for item in self.docker.containers(true, &filters).await? {
            let info = self
                .docker
                .container(text(&item, "/Id").unwrap_or_default())
                .await?;
            if belongs_to(&info, &asked.bot, &asked.space, &self.settings.image) {
                return Ok(Some(info));
            }
        }
        Ok(None)
    }

    async fn count_computers(&self, space: &str) -> Result<u64, Failure> {
        let mut count = 0;
        for item in self.docker.containers(true, &Value::Null).await? {
            if self.is_computer_of(&item, space).await {
                count += 1;
            }
        }
        Ok(count)
    }

    async fn is_computer_of(&self, item: &Value, space: &str) -> bool {
        let image = self.settings.image.as_str();
        let of = |labels: Option<&Value>, name: &str| {
            let label = labels.and_then(|labels| labels.get(name)?.as_str());
            label.map(str::to_owned)
        };
        let space_of = |labels: Option<&Value>| {
            of(labels, "rakazo.spaceId").or_else(|| of(labels, "rakazo.workspaceId"))
        };
        let managed = |labels: Option<&Value>, used: Option<&str>| {
            of(labels, "rakazo.managed").as_deref() == Some("true") || used == Some(image)
        };
        if let Some(labels) = item.get("Labels").filter(|labels| !labels.is_null()) {
            if space_of(Some(labels)).as_deref() != Some(space) {
                return false;
            }
            if managed(Some(labels), text(item, "/Image")) {
                return true;
            }
            // The list can name the image by ID after its tag moved.
        }
        let id = text(item, "/Id").unwrap_or_default();
        // One removed meanwhile does not count.
        let Ok(info) = self.docker.container(id).await else {
            return false;
        };
        let labels = info.pointer("/Config/Labels");
        managed(labels, text(&info, "/Config/Image")) && space_of(labels).as_deref() == Some(space)
    }

    async fn wanted(self: &Arc<Self>, asked: &Asked) -> Result<Wanted, Failure> {
        let settings = &self.settings;
        self.ensure_egress().await?;
        let gpu = Gpu::from_setting(settings.gpu.as_deref())?;
        let own = self.own_container().await;
        let own = own.as_deref();
        // Which host paths a supervisor in a container uses is known only now.
        let used = own.map_or(&[][..], |own| items(own, "/Mounts"));
        let used: Vec<&str> = used
            .iter()
            .filter_map(|mount| text(mount, "/Source"))
            .collect();
        let sources = settings.mounts.iter().map(|mount| mount.source.as_str());
        mounts::check_sources(sources, &used)?;
        let network = self.computer_network(&asked.bot, own)?;
        let owner = network_owner(&settings.data_dir, own);
        let folder = std::env::current_dir()?;
        let path = paths::resolve(&folder.to_string_lossy(), &asked.home);
        if path != paths::join(&[&settings.data_dir, "homes", &asked.bot]) {
            return Err(Failure::new(
                "computer home must be the bot's home directory",
            ));
        }
        // The API normally makes the home. This process may do it as the same user, but root must
        // never create or change paths that a bot controls.
        if !rustix::process::getuid().is_root() {
            tokio::fs::create_dir_all(&path).await?;
        }
        let version = self.docker.api_version();
        let home = Home::locate(&path, &settings.data_dir, own, version).await?;
        let (uid, gid) = if own.is_some() {
            (UID, GID)
        } else {
            own_user()
        };
        Ok(Wanted {
            gpu,
            network,
            owner,
            home,
            user: format!("{uid}:{gid}"),
        })
    }

    /// Whether everything fixed when a computer is made is still as configured.
    fn is_as_configured(&self, info: &Value, asked: &Asked, wanted: &Wanted) -> bool {
        let settings = &self.settings;
        text(info, "/Config/User") == Some(&wanted.user)
            && proxy::dns_matches(info, &settings.dns)
            && mounts::matches(info, &settings.mounts)
            && gpu::matches(info, wanted.gpu.as_ref())
            && compute_gpus_match(info, settings.compute_gpus)
            && asked.locale.matches(info)
            && proxy::pac_matches(info, settings.pac_url.as_deref())
            && control_port_matches(info, settings.control_via_loopback)
            && wanted.home.matches(info)
    }

    /// Starts the computer a bot has. Nothing means that it has to be replaced.
    async fn resume(
        self: &Arc<Self>,
        info: &Value,
        asked: &Asked,
        wanted: &Wanted,
    ) -> Result<Option<Started>, Failure> {
        let id = text(info, "/Id").unwrap_or_default().to_owned();
        let image = self.docker.image(&self.settings.image).await?;
        let running = is_running(info);
        let restricted = self.egress.is_restricted();
        let own_name = network_name(&asked.bot);
        let own_network = wanted.network.as_ref().filter(|name| **name == own_name);
        let mut joined = own_network.and_then(|name| joined_network(info, name).map(str::to_owned));
        let mut network = match own_network {
            Some(name) if restricted || !running => present_network(&self.docker, name).await?,
            _ => None,
        };
        let mut remade = false;
        let has_ipv6 =
            |network: &Value| network.get("EnableIPv6").and_then(Value::as_bool) == Some(true);
        if let Some(name) = own_network
            && !restricted
            && !running
            && joined.is_some()
            && network.as_ref().is_some_and(|network| !has_ipv6(network))
        {
            // Left from a daemon that could not make one with IPv6: given back, so that it is made
            // again below, with IPv6 when that works by now.
            if let Err(error) = self.remove_unused_network(name, Some(&id)).await {
                let message = "computer network reclaim failed";
                self.log.error(message, &error, &[]);
            }
            network = present_network(&self.docker, name).await?;
            remade = network.is_none();
            // The computer can have left a network that is still there.
            let info = self.docker.container(&id).await?;
            joined = joined_network(&info, name).map(str::to_owned);
        }
        // A stop gives the network back, and one made again has another ID: Docker would start the
        // computer without a network, or not at all.
        let current = network.as_ref().and_then(|network| text(network, "/Id"));
        let rejoin = own_network.is_some()
            && !running
            && (remade || joined.is_none() || joined.as_deref() != current);
        // A network made while egress was open is outside the host's rules.
        let covered = own_network.is_none()
            || rejoin
            || !restricted
            || bridge_is_named(network.as_ref(), &asked.bot);
        let on_network = wanted.network.as_deref().is_none_or(|name| {
            network_of(info) == Some(name) && (rejoin || joined_network(info, name).is_some())
        });
        let is_current = text(info, "/Image") == text(&image, "/Id");
        if !is_current || !on_network || !covered || !self.is_as_configured(info, asked, wanted) {
            return Ok(None);
        }
        if rejoin {
            let stale = joined.is_some();
            let rejoined = self.reconnect_computer(&id, &asked.bot, &wanted.owner, stale);
            if !rejoined.await? {
                return Ok(None);
            }
        }
        if !running {
            self.docker.start(&id).await?;
        }
        Ok(Some(Started::Resumed {
            id,
            started: !running,
        }))
    }

    /// Removes the container with the computer's name, when it is this bot's.
    async fn remove_named(self: &Arc<Self>, asked: &Asked) -> bool {
        let Ok(info) = self.docker.container(&container_name(&asked.bot)).await else {
            return false;
        };
        let own = belongs_to(&info, &asked.bot, &asked.space, &self.settings.image);
        // Removed by ID, so a name given to another container meanwhile cannot reach that one.
        let Some(id) = text(&info, "/Id").filter(|_| own) else {
            return false;
        };
        let removed = self.docker.remove(id, true).await.is_ok();
        if removed {
            self.forget_screens(id);
        }
        removed
    }

    async fn make(
        self: &Arc<Self>,
        asked: &Asked,
        options: &Value,
        existing: Option<&str>,
        made: &mut Option<String>,
    ) -> Result<(), Failure> {
        if let Some(existing) = existing {
            if let Err(error) = self.docker.remove(existing, true).await
                && !self.remove_named(asked).await
            {
                let message = "Failed to remove existing computer; name fallback failed";
                return Err(Failure::new(message).caused_by(error));
            }
            self.forget_screens(existing);
        }
        let name = container_name(&asked.bot);
        let create = || self.docker.create_container(Some(&name), options);
        let id = match create().await {
            // The name is taken by a computer a failed start of this bot left behind.
            Err(error) if error.status == Some(409) => {
                if !self.remove_named(asked).await {
                    return Err(error);
                }
                create().await?
            }
            created => created?,
        };
        let id = made.insert(id);
        self.docker.start(id).await
    }

    async fn create(
        self: &Arc<Self>,
        asked: &Asked,
        wanted: &Wanted,
        existing: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Started, Failure> {
        if let Some(limit) = limit.filter(|_| existing.is_none())
            && self.count_computers(&asked.space).await? >= limit
        {
            return Ok(Started::Refused { limit });
        }
        let settings = &self.settings;
        let (uid, gid) = match wanted.user.split_once(':') {
            Some((uid, gid)) => (uid.parse().unwrap_or(UID), gid.parse().unwrap_or(GID)),
            None => (UID, GID),
        };
        let home = paths::join(&[&settings.data_dir, "homes", &asked.bot]);
        home::check(home, uid, gid).await?;
        let network = match self.screen_network() {
            ScreenNetwork::Internal => None,
            _ => self.ensure_network(&asked.bot, &wanted.owner).await?,
        };
        let options = NewComputer {
            image: &settings.image,
            bot: &asked.bot,
            space: &asked.space,
            home: &wanted.home,
            user: &wanted.user,
            control_token: &Uuid::new_v4().to_string(),
            network: wanted.network.as_deref(),
            publish_control: settings.control_via_loopback,
            limits: &settings.limits,
            dns: &settings.dns,
            mounts: &settings.mounts,
            gpu: wanted.gpu.as_ref(),
            compute_gpus: settings.compute_gpus,
            pac_url: settings.pac_url.as_deref(),
            locale: &asked.locale,
        }
        .options();
        let mut made = None;
        if let Err(error) = self.make(asked, &options, existing, &mut made).await {
            // Never forced: a lost answer to the start may hide a computer that runs.
            if let Some(made) = made {
                let _ = self.docker.remove(&made, false).await;
            }
            if let Some(network) = network {
                let _ = self.docker.remove_network(&network).await;
            }
            return Err(error);
        }
        Ok(Started::Created {
            id: made.unwrap_or_default(),
        })
    }

    pub async fn start_computer(self: &Arc<Self>, asked: &Asked) -> Result<Started, Failure> {
        let _bot = self.bots.lock(&asked.bot).await;
        let wanted = self.wanted(asked).await?;
        let existing = self.bot_container(asked).await?;
        if let Some(info) = &existing
            && let Some(resumed) = self.resume(info, asked, &wanted).await?
        {
            return Ok(resumed);
        }
        let existing = existing.as_ref().and_then(|info| text(info, "/Id"));
        let limit = self.settings.space_limit.clone()?;
        // A replaced computer leaves a free place for a moment that no other bot may take.
        let _space = match limit {
            Some(_) => Some(self.spaces.lock(&asked.space).await),
            None => None,
        };
        self.create(asked, &wanted, existing, limit).await
    }
}
