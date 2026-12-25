//! Decides what an update moves to, and whether it may.

use std::collections::HashSet;
use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_core::js::prefix;
use serde_json::{Value, json};

use crate::checkout::Checkout;
use crate::command::{Program, Variables};
use crate::compose::{REMOTE, build, pull, recreate};
use crate::env_file::{
    self, COMPUTER_IMAGE, COMPUTER_TAG, IMAGE, IMAGE_TAG, PREVIOUS_IMAGE_TAG, read, read_filled,
};
use crate::execute::Plan;
use crate::images::{
    DEFAULT_IMAGE_TAG, OFFICIAL_COMPUTER_IMAGE, OFFICIAL_SERVER_IMAGE, Release, commit_tag, is_tag,
    latest, local_tag, reference, releases,
};
use crate::record::{Record, Strategy, now};
use crate::request::{Channel, Request, is_commit, repo_identity};
use crate::{Turn, Updater, computer, refused};

/// The tags the deployment is pinned to. Anything unusable in the `.env` counts as none.
pub struct Tags {
    pub current: String,
    pub previous: Option<String>,
}

impl Tags {
    pub fn read(env: &str) -> Self {
        let tag = |name| read(env, name).filter(|tag| is_tag(tag));
        Self {
            current: tag(IMAGE_TAG).unwrap_or_else(|| DEFAULT_IMAGE_TAG.into()),
            previous: tag(PREVIOUS_IMAGE_TAG),
        }
    }
}

fn strategy(request: &Request) -> (Strategy, &'static str) {
    if request.official {
        (
            Strategy::Pull,
            "Official releases are published as images, so the update is a download and restart.",
        )
    } else {
        (
            Strategy::Build,
            "A fork has no published images, so the server builds this update itself. Expect minutes, not seconds.",
        )
    }
}

/// A fork is current only when its checkout is at the newest commit and that build is deployed.
fn is_build_current(tag: &str, commit: Option<&str>, newest: &str) -> Result<bool, Failure> {
    if commit != Some(newest) {
        return Ok(false);
    }
    Ok(tag == local_tag(newest)?)
}

/// What an update pulls.
struct Target {
    tag: String,
    commit: String,
    /// What to call it: its release, or its tag when it is not one.
    name: String,
    releases: Vec<Release>,
}

/// Whether two addresses name different repositories.
fn differ(one: &str, other: &str) -> bool {
    repo_identity(one) != repo_identity(other)
}

impl Updater {
    pub async fn env(&self) -> Result<String, Failure> {
        env_file::load(&self.settings.env_file).await
    }

    async fn release(&self, url: &str) -> Result<Target, Failure> {
        let listed = self.fetch(&["ls-remote", "--tags", "--", url]).await;
        if !listed.ok {
            return Err(refused(format!(
                "Could not read releases from {url}: {}",
                listed.output
            )));
        }
        let releases = releases(&listed.stdout);
        let Some(release) = latest(&releases).cloned() else {
            return Err(refused(format!(
                "{url} has no published release tags, so there is no image to pull."
            )));
        };
        Ok(Target {
            tag: commit_tag(&release.commit)?,
            commit: release.commit,
            name: release.tag,
            releases,
        })
    }

    /// The newest published build. It is pinned to its commit: the `edge` tag moves.
    async fn newest_build(&self, request: &Request) -> Result<Target, Failure> {
        let commit = if request.branch == "main" {
            let edge = reference(&self.settings.image, "edge")?;
            let format = "{{range .Image}}{{or (index .Config.Labels \"org.opencontainers.image.revision\") \"missing\"}}{{println}}{{end}}";
            let args = ["buildx", "imagetools", "inspect", &edge, "--format", format];
            let runner = &self.runner;
            let limit = crate::REMOTE_LIMIT;
            let found = runner.run(Program::Docker, &args, limit, &[]).await;
            let revisions: HashSet<&str> = found.words().collect();
            let mut revisions = revisions.into_iter();
            match (revisions.next(), revisions.next()) {
                (Some(commit), None) if found.ok && is_commit(commit) => commit.to_lowercase(),
                _ => {
                    return Err(refused(
                        "Could not verify the published main snapshot. Check the edge image in the registry.",
                    ));
                }
            }
        } else {
            self.remote_head(&request.repo_url, &request.branch).await?
        };
        let tag = commit_tag(&commit)?;
        Ok(Target {
            name: tag.clone(),
            tag,
            commit,
            releases: Vec::new(),
        })
    }

    async fn planned(&self, request: Request) -> Result<Value, Failure> {
        let env = self.env().await?;
        let tags = Tags::read(&env);
        let (strategy, reason) = strategy(&request);
        let checkout = self.checkout().await;
        let (tag, commit, reason, current) = if strategy == Strategy::Build {
            let commit = self.remote_head(&request.repo_url, &request.branch).await?;
            let current = is_build_current(&tags.current, checkout.commit.as_deref(), &commit)?;
            (None, commit, reason.to_owned(), current)
        } else if request.channel == Channel::Main {
            let target = self.newest_build(&request).await?;
            let computer = self.computer(&env, &target.tag).await?;
            let current = target.tag == tags.current && computer.is_none_or(|own| own.current);
            let short = prefix(&target.commit, 7);
            let reason = format!("{reason} Latest {} build: {short}.", request.branch);
            (Some(target.tag), target.commit, reason, current)
        } else {
            let target = self.release(&request.repo_url).await?;
            let current = target.tag == tags.current;
            let reason = format!("{reason} Latest stable release: {}.", target.name);
            (Some(target.tag), target.commit, reason, current)
        };
        Ok(json!({
            "strategy": strategy.name(),
            "reason": reason,
            "currentTag": tags.current,
            "previousTag": tags.previous,
            "targetTag": tag,
            "targetCommit": commit,
            "upToDate": current,
            "checkout": checkout.json(),
        }))
    }

    /// What an update would do. It changes nothing.
    pub async fn plan(&self, request: Request) -> Result<Value, Failure> {
        let turn = Turn::take(&self.planning, "A plan is already running.")?;
        self.finish(turn, Box::pin(self.planned(request))).await
    }

    /// The image names a scheduled update uses: only the official ones.
    fn official_images(&self, env: &str) -> Result<Variables, Failure> {
        let image = read_filled(env, IMAGE).unwrap_or_else(|| OFFICIAL_SERVER_IMAGE.into());
        let computer = self.updates_computer().then(|| computer::image(env));
        let fine = self.settings.image == OFFICIAL_SERVER_IMAGE
            && image == OFFICIAL_SERVER_IMAGE
            && computer
                .as_ref()
                .is_none_or(|image| image == OFFICIAL_COMPUTER_IMAGE);
        if !fine {
            return Err(refused(
                "Scheduled updates require official stable image repositories in the deployment environment. Review image configuration and restart the updater after changes.",
            ));
        }
        let computer = computer.map(|image| (COMPUTER_IMAGE, image));
        Ok([(IMAGE, image)].into_iter().chain(computer).collect())
    }

    async fn build(&self, request: Request, tags: Tags) -> Result<Record, Failure> {
        let checkout = self.checkout().await;
        if !checkout.present {
            return Err(refused(
                "Building a fork needs the deployment's git checkout, and RAKAZO_DEPLOY_DIR has no .git directory. Clone the fork to the deployment directory, or switch back to the official repository to use published images.",
            ));
        }
        let Some(remote) = checkout.remote_url.clone() else {
            return Err(refused(format!(
                "Building a fork needs the deployment checkout to have an {REMOTE} remote. Add it or clone the fork again before updating."
            )));
        };
        if checkout.is_dirty() {
            return Err(refused(
                "The deployment checkout has changed or untracked source files, or its state could not be verified. Commit, stash, clean, or fix it before updating.",
            ));
        }
        if !checkout.commit.as_deref().is_some_and(is_commit) {
            return Err(refused(
                "The deployment checkout's current commit could not be verified. Fix it before updating.",
            ));
        }
        let newest = self.remote_head(&request.repo_url, &request.branch).await?;
        if is_build_current(&tags.current, checkout.commit.as_deref(), &newest)? {
            return Ok(Record::up_to_date(
                &request.repo_url,
                &request.branch,
                &tags.current,
                Strategy::Build,
                checkout.commit,
            ));
        }
        let repoint = differ(&remote, &request.repo_url);
        self.execute(Plan {
            is_main: request.channel == Channel::Main,
            strategy: Strategy::Build,
            can_recover: true,
            image_names: Vec::new(),
            running_images: None,
            computer: None,
            from_tag: tags.current,
            previous_tag: tags.previous,
            to_tag: None,
            from_commit: checkout.commit,
            from_branch: checkout.branch,
            to_commit: None,
            restore_remote: repoint.then_some(remote),
            steps: build(&self.settings, &request, repoint),
            advice: "The updater built the fork and recreated the API, worker, and web containers. Migrations ran inside the new API container before it started serving.".into(),
            repo_url: request.repo_url,
            branch: request.branch,
        })
        .await
    }

    /// Everything an update by download is made of, before what to move to is known.
    fn download(&self, request: &Request, tags: Tags, checkout: Checkout, to: &Target) -> Plan {
        Plan {
            repo_url: request.repo_url.clone(),
            branch: request.branch.clone(),
            is_main: request.channel == Channel::Main,
            strategy: Strategy::Pull,
            can_recover: true,
            image_names: Vec::new(),
            running_images: None,
            computer: None,
            from_tag: tags.current,
            previous_tag: tags.previous,
            to_tag: Some(to.tag.clone()),
            from_commit: checkout.commit,
            from_branch: checkout.branch,
            to_commit: Some(to.commit.clone()),
            restore_remote: None,
            steps: vec![pull(&self.settings), recreate(&self.settings)],
            advice: format!(
                "The updater deployed {} from its full source-commit image tag and recreated the API, worker, and web containers. Migrations ran inside the new API container before it became healthy.",
                to.name
            ),
        }
    }

    fn current(request: &Request, to: Target) -> Record {
        let (url, branch) = (&request.repo_url, &request.branch);
        Record::up_to_date(url, branch, &to.tag, Strategy::Pull, Some(to.commit))
    }

    async fn applied(&self, request: Request) -> Result<Record, Failure> {
        let env = self.env().await?;
        let tags = Tags::read(&env);
        if strategy(&request).0 == Strategy::Build {
            return self.build(request, tags).await;
        }
        let checkout = self.checkout().await;
        let target = match request.channel {
            Channel::Main => self.newest_build(&request).await?,
            Channel::Stable => self.release(&request.repo_url).await?,
        };
        let computer = self.computer(&env, &target.tag).await?;
        let is_computer_current = computer.as_ref().is_none_or(|own| own.current);
        if target.tag == tags.current && is_computer_current {
            return Ok(Self::current(&request, target));
        }
        self.execute(Plan {
            can_recover: computer.as_ref().is_none_or(|own| own.uniform),
            computer: computer.map(|own| own.tags),
            ..self.download(&request, tags, checkout, &target)
        })
        .await
    }

    /// An update nobody watches: only to a stable release, and only from one.
    async fn scheduled(&self, request: &Request) -> Result<Record, Failure> {
        let env = self.env().await?;
        let image_names = self.official_images(&env)?;
        let mut tags = Tags::read(&env);
        let mut checkout = self.checkout().await;
        let target = self.release(&request.repo_url).await?;
        let runtime = self.runtime(&target.releases).await?;
        let computer = self.scheduled_computer(&runtime, &env, &target.tag).await?;
        self.cache_baseline(&runtime).await?;
        let is_computer_current = computer.as_ref().is_none_or(|own| own.current);
        if runtime.uniform && runtime.commit == target.commit && is_computer_current {
            let mut pins = Vec::new();
            if tags.current != target.tag {
                pins.push((IMAGE_TAG, target.tag.clone()));
            }
            if computer.is_some_and(|own| own.tags.restore != target.tag) {
                pins.push((COMPUTER_TAG, target.tag.clone()));
            }
            if !pins.is_empty() {
                env_file::store(&self.settings.env_file, pins).await?;
            }
            return Ok(Self::current(request, target));
        }
        let is_uniform = computer.as_ref().is_none_or(|own| own.uniform);
        let can_recover = runtime.uniform && runtime.tag != target.tag && is_uniform;
        let running_images = Some(runtime.images());
        // Going back means to what runs, not to what an old `.env` names.
        tags.current = runtime.tag;
        checkout.commit = Some(runtime.commit);
        self.execute(Plan {
            can_recover,
            image_names,
            running_images,
            computer: computer.map(|own| own.tags),
            ..self.download(request, tags, checkout, &target)
        })
        .await
    }

    async fn rolled_back(&self) -> Result<Record, Failure> {
        let env = self.env().await?;
        let tags = Tags::read(&env);
        let computer = self.rollback_computer(&env).await?;
        let Some(to) = tags.previous.clone() else {
            return Err(refused(
                "No previous image tag was recorded, so there is nothing to roll back to.",
            ));
        };
        if to == tags.current {
            return Err(refused(
                "The previous image tag is the one already running.",
            ));
        }
        let checkout = self.checkout().await;
        self.execute(Plan {
            repo_url: String::new(),
            branch: String::new(),
            is_main: false,
            strategy: Strategy::Pull,
            can_recover: computer.as_ref().is_none_or(|tags| tags.source_available),
            image_names: Vec::new(),
            running_images: None,
            computer,
            from_tag: tags.current,
            previous_tag: tags.previous,
            advice: format!("Rolled back to {to}. Database migrations are not reversed: if the newer version added a migration, roll forward again or restore a database backup."),
            to_tag: Some(to),
            from_commit: checkout.commit,
            from_branch: checkout.branch,
            to_commit: None,
            restore_remote: None,
            // A tag can move in the registry, so the image that ran here is used and none pulled.
            steps: vec![recreate(&self.settings)],
        })
        .await
    }

    pub async fn apply(&self, request: Request) -> Result<Record, Failure> {
        let turn = self.update_turn()?;
        let work = async { Ok(self.remember(self.applied(request).await?)) };
        self.finish(turn, Box::pin(work)).await
    }

    /// Starts an update that the caller does not wait for.
    pub fn start(self: &Arc<Self>, request: Request) -> Result<(), Failure> {
        let turn = self.update_turn()?;
        let updater = self.clone();
        let started_at = now();
        drop(self.work.spawn(rakazo_core::logging::inherit(async move {
            let _turn = turn;
            let (url, branch) = (request.repo_url.clone(), request.branch.clone());
            let record = updater.applied(request).await.unwrap_or_else(|failure| {
                updater.log.error("background update failed", &failure, &[]);
                Record::refused(&url, &branch, started_at, failure.message)
            });
            updater.remember(record);
        })));
        Ok(())
    }

    pub async fn apply_scheduled(&self) -> Result<Record, Failure> {
        let turn = self.update_turn()?;
        let work = async {
            let request = Request::scheduled();
            let started_at = now();
            let done = self.scheduled(&request).await;
            // Nobody is told of this failure, so the settings page shows it.
            self.remember(match &done {
                Ok(record) => record.clone(),
                Err(failure) => {
                    let message = failure.message.clone();
                    Record::refused(&request.repo_url, &request.branch, started_at, message)
                }
            });
            done
        };
        self.finish(turn, Box::pin(work)).await
    }

    pub async fn roll_back(&self) -> Result<Record, Failure> {
        let turn = self.update_turn()?;
        let work = async { Ok(self.remember(self.rolled_back().await?)) };
        self.finish(turn, Box::pin(work)).await
    }
}
