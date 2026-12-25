//! The image that bots' computers are made from, when this deployment updates it too.

use rakazo_core::failure::Failure;
use sha2::{Digest, Sha256};

use crate::env_file::{COMPUTER_IMAGE, COMPUTER_TAG, PREVIOUS_COMPUTER_TAG, read, read_filled};
use crate::images::{OFFICIAL_COMPUTER_IMAGE, image_digest, is_tag, reference};
use crate::runtime::Runtime;
use crate::{Updater, refused};

const SUPERVISOR: &str = "supervisor";

/// The computer image's tags around an update.
#[derive(Clone, Debug)]
pub struct Tags {
    /// What the running supervisor makes computers from.
    pub from: String,
    /// What the deployment's `.env` said.
    pub restore: String,
    pub source_available: bool,
    pub previous: Option<String>,
    pub to: String,
}

pub struct Computer {
    pub tags: Tags,
    /// Whether every supervisor already uses the new tag.
    pub current: bool,
    /// Whether every supervisor uses the same image, and it is here.
    pub uniform: bool,
}

/// The computer image's name in this deployment.
pub fn image(env: &str) -> String {
    read_filled(env, COMPUTER_IMAGE).unwrap_or_else(|| OFFICIAL_COMPUTER_IMAGE.into())
}

impl Updater {
    /// Marks the images this deployment keeps for going back, so two deployments on one host never
    /// take each other's away.
    pub fn cache_prefix(&self) -> String {
        let name = hex::encode(Sha256::digest(&self.settings.project));
        format!("cached-{}-", name.get(..16).unwrap_or_default())
    }

    pub fn updates_computer(&self) -> bool {
        self.settings.updates("computer")
    }

    /// The image a supervisor makes computers from.
    pub async fn supervisor_image(&self, id: &str) -> Option<String> {
        let variable = format!("process.env.{COMPUTER_IMAGE}");
        let args = ["exec", id, "node", "-p", &variable];
        let found = self.docker(&args).await;
        found.ok.then(|| found.text().to_owned())
    }

    /// The computer around going back to the previous update.
    pub async fn rollback_computer(&self, env: &str) -> Result<Option<Tags>, Failure> {
        if !self.updates_computer() {
            return Ok(None);
        }
        let previous = read(env, PREVIOUS_COMPUTER_TAG).filter(|tag| is_tag(tag));
        let previous = previous.ok_or_else(|| {
            refused("Rollback requires a valid previous computer image pin. Restore the matching cached computer pin or repair the application and computer images manually before retrying. Nothing was recreated.")
        })?;
        let reference = reference(&image(env), &previous)?;
        if self.image_id(&reference).await.is_none() {
            return Err(refused(
                "The previous computer image is not cached locally. Restore it before retrying rollback. Nothing was recreated.",
            ));
        }
        let computer = self.computer(env, &previous).await?;
        Ok(computer.map(|computer| computer.tags))
    }

    /// The computer around an update someone asked for.
    pub async fn computer(&self, env: &str, to: &str) -> Result<Option<Computer>, Failure> {
        if !self.updates_computer() {
            return Ok(None);
        }
        let project = Some(self.settings.project.as_str());
        let ids = self
            .containers(project, SUPERVISOR)
            .await
            .ok_or_else(|| refused("Could not identify the running supervisor before updating."))?;
        self.selection(env, to, &ids).await.map(Some)
    }

    /// The computer around an update nobody asked for.
    pub async fn scheduled_computer(
        &self,
        runtime: &Runtime,
        env: &str,
        to: &str,
    ) -> Result<Option<Computer>, Failure> {
        if !self.updates_computer() {
            return Ok(None);
        }
        let own = runtime.services.iter();
        let own = own.filter(|service| service.name == SUPERVISOR);
        let ids: Vec<String> = own.map(|service| service.id.clone()).collect();
        self.selection(env, to, &ids).await.map(Some)
    }

    async fn selection(&self, env: &str, to: &str, ids: &[String]) -> Result<Computer, Failure> {
        if !self.settings.updates(SUPERVISOR) {
            return Err(refused(
                "Managing computer updates also requires supervisor in RAKAZO_UPDATE_SERVICES.",
            ));
        }
        let image = image(env);
        let pinned = read_filled(env, COMPUTER_TAG).unwrap_or_else(|| "latest".into());
        if !is_tag(&pinned) {
            return Err(refused("The configured computer image tag is invalid."));
        }
        let mut tags: Vec<String> = Vec::new();
        for id in ids {
            let used = self.supervisor_image(id).await;
            let tag = used
                .as_deref()
                .and_then(|used| used.strip_prefix(&image)?.strip_prefix(':'))
                .filter(|tag| is_tag(tag));
            let tag = tag.ok_or_else(|| {
                refused("Could not verify the supervisor's computer image before updating.")
            })?;
            tags.push(tag.to_owned());
        }
        let from = tags.first().unwrap_or(&pinned).clone();
        let available = self.image_id(&reference(&image, &from)?).await.is_some();
        let uniform = available && !tags.is_empty() && tags.iter().all(|tag| *tag == from);
        Ok(Computer {
            current: uniform && from == to,
            uniform,
            tags: Tags {
                from,
                restore: pinned,
                source_available: uniform,
                previous: read(env, PREVIOUS_COMPUTER_TAG),
                to: to.to_owned(),
            },
        })
    }

    /// Gives an image a tag of its own, which no pull and no new release can move.
    pub async fn cache_computer(&self, env: &str, tag: &str) -> Result<String, Failure> {
        const FAILED: &str = "Could not cache the previous computer image. Nothing was recreated.";
        let image = image(env);
        let id = self.image_id(&reference(&image, tag)?).await;
        let id = id.ok_or_else(|| refused(FAILED))?;
        let digest = image_digest(&id).unwrap_or_default();
        let cached = format!("{}{digest}", self.cache_prefix());
        let tagged = ["image", "tag", &id, &reference(&image, &cached)?];
        if !self.docker(&tagged).await.ok {
            return Err(refused(FAILED));
        }
        Ok(cached)
    }
}
