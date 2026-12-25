//! What runs now, read from the containers themselves: an update nobody watches must not trust what
//! the deployment's `.env` says about them.

use rakazo_core::failure::Failure;

use crate::images::{Release, commit_tag, image_digest, is_container_id, latest, reference};
use crate::request::is_commit;
use crate::{Updater, refused};

const COMPUTER: &str = "computer";

pub struct Service {
    pub name: String,
    pub id: String,
    pub commit: String,
    pub image_id: String,
}

pub struct Runtime {
    pub services: Vec<Service>,
    /// The newest release any service runs.
    pub commit: String,
    pub tag: String,
    image_id: String,
    /// Whether every service runs that release.
    pub uniform: bool,
}

impl Runtime {
    /// The images the services run from, each once.
    pub fn images(&self) -> Vec<String> {
        let mut images: Vec<String> = Vec::new();
        for service in &self.services {
            if !images.contains(&service.image_id) {
                images.push(service.image_id.clone());
            }
        }
        images
    }
}

impl Updater {
    /// The running containers of a service, or nothing when they cannot be told.
    pub async fn containers(&self, project: Option<&str>, service: &str) -> Option<Vec<String>> {
        let project = project.map(|name| format!("label=com.docker.compose.project={name}"));
        let service = format!("label=com.docker.compose.service={service}");
        let mut args = vec!["ps"];
        for filter in project.iter().chain([&service]) {
            args.extend(["--filter", filter]);
        }
        args.extend(["--format", "{{.ID}}"]);
        let listed = self.docker(&args).await;
        let ids: Vec<String> = listed.words().map(str::to_owned).collect();
        (listed.ok && ids.iter().all(|id| is_container_id(id))).then_some(ids)
    }

    /// The local ID of an image.
    pub async fn image_id(&self, reference: &str) -> Option<String> {
        let args = ["image", "inspect", reference, "--format", "{{.Id}}"];
        let found = self.docker(&args).await;
        let id = found.text();
        (found.ok && image_digest(id).is_some()).then(|| id.to_owned())
    }

    async fn service(
        &self,
        name: &str,
        id: String,
        releases: &[Release],
    ) -> Result<Service, Failure> {
        let args = ["exec", &id, "node", "-p", "process.env.GIT_SHA"];
        let source = self.docker(&args).await;
        let commit = source.text();
        let own = releases.iter().filter(|release| release.commit == commit);
        if !source.ok || !is_commit(commit) || latest(own).is_none() {
            return Err(refused(format!(
                "The running {name} could not be verified as a published stable release. Scheduled updates were refused to avoid downgrading an edge or unknown build. Review release notes and migrate to stable manually first."
            )));
        }
        let args = ["inspect", &id, "--format", "{{.Image}}"];
        let image = self.docker(&args).await;
        let image_id = image.text();
        if !image.ok || image_digest(image_id).is_none() {
            return Err(refused(format!(
                "Could not verify the running {name} image ID."
            )));
        }
        Ok(Service {
            name: name.to_owned(),
            commit: commit.to_owned(),
            image_id: image_id.to_owned(),
            id,
        })
    }

    pub async fn runtime(&self, releases: &[Release]) -> Result<Runtime, Failure> {
        let mut services = Vec::new();
        let mut missing = false;
        let project = Some(self.settings.project.as_str());
        // Compose only pulls or builds the computer; nothing of it runs as a service.
        for name in self
            .settings
            .services
            .iter()
            .filter(|name| *name != COMPUTER)
        {
            let ids = self.containers(project, name).await.ok_or_else(|| {
                refused(format!(
                    "Could not identify the running {name}; scheduled updates were refused."
                ))
            })?;
            if ids.is_empty() {
                if name == "api" {
                    return Err(refused(
                        "Could not identify the running API; scheduled updates were refused.",
                    ));
                }
                missing = true;
            }
            for id in ids {
                services.push(self.service(name, id, releases).await?);
            }
        }
        let runs = |release: &&Release| {
            let commit = &release.commit;
            services.iter().any(|service| service.commit == *commit)
        };
        let baseline = latest(releases.iter().filter(runs));
        let found = baseline.and_then(|release| {
            let mut services = services.iter();
            services.find(|service| service.commit == release.commit)
        });
        let Some((commit, image_id)) =
            found.map(|service| (service.commit.clone(), service.image_id.clone()))
        else {
            return Err(refused("Could not establish a running stable baseline."));
        };
        let uniform = !missing
            && services
                .iter()
                .all(|service| service.commit == commit && service.image_id == image_id);
        Ok(Runtime {
            services,
            tag: commit_tag(&commit)?,
            commit,
            image_id,
            uniform,
        })
    }

    /// Keeps the running release's published image here, to go back to. An image built here is
    /// never given the name of a published one.
    pub async fn cache_baseline(&self, runtime: &Runtime) -> Result<(), Failure> {
        let image = reference(&self.settings.image, &runtime.tag)?;
        let inspect = ["image", "inspect", &image, "--format", "{{.Id}}"];
        let mut published = self.docker(&inspect).await;
        if !published.ok {
            if !self.docker(&["pull", &image]).await.ok {
                return Err(refused(
                    "Could not cache the published running release image.",
                ));
            }
            published = self.docker(&inspect).await;
        }
        if !published.ok || published.text() != runtime.image_id {
            return Err(refused(
                "The running image differs from the published source-commit image. Migrate this source-built or overridden deployment to published stable images manually before scheduling updates.",
            ));
        }
        Ok(())
    }
}
