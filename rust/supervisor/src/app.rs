//! What every request shares.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use rakazo_core::failure::Failure;
use rakazo_core::locks::{KeyedLocks, hold};
use rakazo_core::logging::{Logger, inherit};
use regex::Regex;
use serde_json::Value;

use crate::computer::image;
use crate::docker::Docker;
use crate::egress::Egress;
use crate::exec::Readings;
use crate::networks::Peers;
use crate::screens::Screens;
use crate::settings::{ScreenNetwork, Settings};

pub type Job = Shared<BoxFuture<'static, Result<(), Failure>>>;

pub struct App {
    pub settings: Settings,
    pub docker: Docker,
    pub log: Logger,
    /// Creating, stopping and deleting one bot's computer take turns, so a delete cannot remove a
    /// network a create still needs.
    pub bots: KeyedLocks,
    /// Counting and creating a Space's computers take turns, so bots cannot race past its cap.
    /// Taken inside the bot's lock, never the other way round.
    pub spaces: KeyedLocks,
    pub screens: Screens,
    pub peers: Peers,
    pub egress: Egress,
    pub readings: Readings,
    image: Mutex<Option<Job>>,
    /// The container the supervisor itself runs in, once Docker named it.
    own: Mutex<Option<Arc<Value>>>,
}

/// The ID in the path a container's `/etc/hostname` is mounted from.
fn id_from_mounts(mounts: &str) -> Option<String> {
    let source = Regex::new(r"/([0-9a-f]{64})/(?:userdata/)?hostname$").ok()?;
    mounts.lines().find_map(|line| {
        let mut fields = line.split(' ').skip(3);
        let (root, target) = (fields.next()?, fields.next()?);
        let id = source.captures(root)?.get(1)?;
        (target == "/etc/hostname").then(|| id.as_str().to_owned())
    })
}

impl App {
    pub fn new(settings: Settings, docker: Docker, log: Logger) -> Arc<Self> {
        Arc::new(Self {
            egress: Egress::new(settings.egress),
            settings,
            docker,
            log,
            bots: KeyedLocks::default(),
            spaces: KeyedLocks::default(),
            screens: Screens::default(),
            peers: Peers::default(),
            readings: Readings::default(),
            image: Mutex::default(),
            own: Mutex::default(),
        })
    }

    /// Runs work nobody waits for. It ends by itself, or with the process.
    pub fn spawn(work: impl Future<Output = ()> + Send + 'static) {
        drop(tokio::spawn(inherit(work)));
    }

    /// Starts work that several callers can wait for.
    pub fn job(work: impl Future<Output = Result<(), Failure>> + Send + 'static) -> Job {
        let task = tokio::spawn(inherit(work));
        async move {
            task.await
                .unwrap_or_else(|_| Err(Failure::new("the supervisor stopped this work")))
        }
        .boxed()
        .shared()
    }

    /// Makes sure the computer image exists. Callers that come while it is made wait for the same
    /// pull or build; it is checked again the next time.
    pub async fn ensure_image(self: &Arc<Self>) -> Result<(), Failure> {
        let job = {
            let mut running = hold(&self.image);
            match &*running {
                Some(job) if job.peek().is_none() => job.clone(),
                _ => {
                    let app = self.clone();
                    let job = Self::job(async move {
                        let folder: PathBuf = app.settings.image_context.clone();
                        image::provide(&app.docker, &app.settings.image, folder, &app.log).await
                    });
                    running.insert(job).clone()
                }
            }
        };
        job.await
    }

    /// The container the supervisor runs in, or nothing when it runs on the host.
    pub async fn own_container(&self) -> Option<Arc<Value>> {
        if let Some(own) = &*hold(&self.own) {
            return Some(own.clone());
        }
        let hostname = self.settings.hostname.as_deref()?;
        let mut found = self.docker.container(hostname).await.ok();
        // A container recreated from a copied configuration keeps the old hostname, which can name
        // a container that is gone. Docker mounts /etc/hostname from the container's own folder.
        if found.is_none() {
            let mounts = tokio::fs::read_to_string("/proc/self/mountinfo").await;
            let id = mounts.ok().and_then(|mounts| id_from_mounts(&mounts));
            if let Some(id) = id {
                found = self.docker.container(&id).await.ok();
            }
        }
        let found = Arc::new(found?);
        *hold(&self.own) = Some(found.clone());
        Some(found)
    }

    pub fn screen_network(&self) -> ScreenNetwork {
        self.settings.screen_network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_own_container_in_the_mounts() {
        let id = "ab".repeat(32);
        let line = |root: &str| format!("1 2 0:1 / / rw\n3 1 8:1 {root} /etc/hostname rw - ext4");
        let docker = line(&format!("/var/lib/docker/containers/{id}/hostname"));
        assert_eq!(id_from_mounts(&docker), Some(id.clone()));
        let podman = line(&format!("/containers/{id}/userdata/hostname"));
        assert_eq!(id_from_mounts(&podman), Some(id));
        assert_eq!(id_from_mounts(&line("/etc/hostname")), None);
    }
}
