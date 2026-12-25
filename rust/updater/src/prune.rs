//! Takes away the images that no update can go back to any more. Docker itself refuses to remove an
//! image that a container uses.

use std::collections::HashSet;

use rakazo_core::failure::Failure;
use serde_json::Value;

use crate::Updater;
use crate::computer;
use crate::env_file::{COMPUTER_TAG, IMAGE_TAG, PREVIOUS_COMPUTER_TAG, PREVIOUS_IMAGE_TAG, read};
use crate::images::{is_commit_tag, is_digest, reference};

/// The tags that stay.
type Kept = HashSet<String>;

fn kept(env: &str, names: [&str; 2]) -> Kept {
    names
        .into_iter()
        .filter_map(|name| read(env, name))
        .collect()
}

/// The tag in a reference to `image`.
fn tag_of<'r>(reference: &'r str, image: &str) -> Option<&'r str> {
    reference.strip_prefix(image)?.strip_prefix(':')
}

impl Updater {
    async fn tags(&self, image: &str, failed: &str) -> Result<Vec<String>, Failure> {
        let args = ["image", "ls", image, "--format", "{{.Tag}}"];
        let listed = self.docker(&args).await;
        if !listed.ok {
            return Err(Failure::new(failed));
        }
        Ok(listed.words().map(str::to_owned).collect())
    }

    pub async fn prune(&self, env: &str) -> Result<(), Failure> {
        let format = "{{.Label \"com.docker.compose.project\"}}\t{{.Label \"rakazo.managed\"}}";
        let listed = self.docker(&["ps", "-a", "--format", format]).await;
        if !listed.ok {
            return Err(Failure::new(
                "Could not inspect project ownership before image cleanup.",
            ));
        }
        let lines = listed.stdout.strip_suffix('\n').unwrap_or(&listed.stdout);
        // Another deployment's images to go back to do not show as used, so with one here nothing
        // is removed. Bots' computers belong to no project, and show the images they use.
        let foreign = |line: &str| {
            let mut fields = line.strip_suffix('\r').unwrap_or(line).split('\t');
            let project = fields.next().unwrap_or_default();
            let is_computer = project.is_empty() && fields.next() == Some("true");
            project != self.settings.project && !is_computer
        };
        if lines.split('\n').any(foreign) {
            return Ok(());
        }
        let releases = self.prune_releases(env);
        self.log
            .best_effort("prune obsolete application release images", releases)
            .await;
        if self.updates_computer() {
            let computers = self.prune_computers(env);
            self.log
                .best_effort("prune obsolete computer images", computers)
                .await;
        }
        Ok(())
    }

    async fn prune_releases(&self, env: &str) -> Result<(), Failure> {
        let image = &self.settings.image;
        let failed = "Could not list application release images.";
        let tags = self.tags(image, failed).await?;
        let kept = kept(env, [IMAGE_TAG, PREVIOUS_IMAGE_TAG]);
        self.remove_releases(image, &kept, &tags).await
    }

    async fn prune_computers(&self, env: &str) -> Result<(), Failure> {
        let image = computer::image(env);
        let mut kept = kept(env, [COMPUTER_TAG, PREVIOUS_COMPUTER_TAG]);
        let failed = "Could not list computer rollback cache tags.";
        let tags = self.tags(&image, failed).await?;
        let supervisors = self.containers(None, "supervisor").await.ok_or_else(|| {
            Failure::new("Could not identify supervisors before computer image cleanup.")
        })?;
        for id in supervisors {
            let used = self.supervisor_image(&id).await.ok_or_else(|| {
                Failure::new("Could not inspect supervisor image references before cleanup.")
            })?;
            kept.extend(tag_of(&used, &image).map(str::to_owned));
        }
        let prefix = self.cache_prefix();
        let mut seen = HashSet::new();
        let mut failed = Vec::new();
        for tag in &tags {
            let cached = tag.strip_prefix(&prefix).is_some_and(is_digest);
            if !cached || kept.contains(tag) || !seen.insert(tag) {
                continue;
            }
            let args = ["image", "rm", &reference(&image, tag)?];
            if !self.docker(&args).await.ok {
                failed.push(tag.as_str());
            }
        }
        self.remove_releases(&image, &kept, &tags).await?;
        if !failed.is_empty() {
            return Err(Failure::new(format!(
                "Could not remove obsolete computer cache tags: {}.",
                failed.join(", ")
            )));
        }
        Ok(())
    }

    /// Removes the images that only obsolete releases name. Any other name keeps an image.
    async fn remove_releases(
        &self,
        image: &str,
        kept: &Kept,
        tags: &[String],
    ) -> Result<(), Failure> {
        let mut done = HashSet::new();
        for tag in tags.iter().filter(|tag| is_commit_tag(tag)) {
            if kept.contains(tag) || done.contains(tag) {
                continue;
            }
            let own = reference(image, tag)?;
            let args = ["image", "inspect", &own, "--format", "{{json .RepoTags}}"];
            let found = self.docker(&args).await;
            if !found.ok {
                return Err(Failure::new(
                    "Could not inspect release references before cleanup.",
                ));
            }
            let Value::Array(names) = serde_json::from_str(&found.stdout)? else {
                continue;
            };
            let obsolete = |name: &Value| {
                let name = name.as_str()?;
                let tag = tag_of(name, image)?;
                (is_commit_tag(tag) && !kept.contains(tag)).then(|| name.to_owned())
            };
            let names: Option<Vec<String>> = names.iter().map(obsolete).collect();
            let Some(names) = names.filter(|names| !names.is_empty()) else {
                continue;
            };
            let filter = format!("ancestor={own}");
            let args = ["ps", "-a", "--filter", &filter, "--format", "{{.ID}}"];
            let users = self.docker(&args).await;
            if !users.ok {
                return Err(Failure::new(
                    "Could not inspect release image usage before cleanup.",
                ));
            }
            if !users.text().is_empty() {
                continue;
            }
            done.extend(
                names
                    .iter()
                    .filter_map(|name| tag_of(name, image))
                    .map(str::to_owned),
            );
            let mut args = vec!["image", "rm"];
            args.extend(names.iter().map(String::as_str));
            if !self.docker(&args).await.ok {
                return Err(Failure::new("Could not remove an obsolete release image."));
            }
        }
        Ok(())
    }
}
