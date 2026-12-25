//! Runs an update's steps, and puts everything back when one fails.

use std::time::Duration;

use rakazo_core::failure::Failure;
use regress::Regex;

use crate::Updater;
use crate::checkout::Checkout;
use crate::command::{Program, Variables};
use crate::compose::{REMOTE, Step, recover, set_remote};
use crate::computer;
use crate::env_file::{
    self, Assignments, COMPUTER_TAG, IMAGE_TAG, PREVIOUS_COMPUTER_TAG, PREVIOUS_IMAGE_TAG,
    read_filled,
};
use crate::images::{local_tag, reference};
use crate::migrations::DEPLOYED_MIGRATIONS;
use crate::record::{Record, Restart, StepDone, Strategy, now};
use crate::request::is_commit;

/// A recreate can build, wait up to 50 minutes for the worker's running jobs, and then wait for the
/// new services to become healthy.
const RECREATE_LIMIT: Duration = Duration::from_secs(5_400);
const NOT_YET_PUBLISHED: &str =
    r#"manifest unknown|failed to resolve reference "[^"\n]+": (?:\S+: )?not found\b"#;
const DATABASE_PASSWORD: &str = "POSTGRES_APP_PASSWORD";

fn limit(id: &str) -> Duration {
    match id {
        "remote" => crate::REMOTE_LIMIT,
        "fetch" => crate::FETCH_LIMIT,
        "checkout" | "merge" => Duration::from_secs(60),
        "pull" => Duration::from_secs(600),
        "recreate" | "recover" => RECREATE_LIMIT,
        _ => crate::READ_LIMIT,
    }
}

/// Everything about one update that was decided before its first step.
pub struct Plan {
    pub repo_url: String,
    pub branch: String,
    /// Whether it follows the newest build rather than releases.
    pub is_main: bool,
    pub strategy: Strategy,
    /// Whether there is one whole earlier release to go back to.
    pub can_recover: bool,
    /// The image names a scheduled update was checked with, whatever the `.env` says later.
    pub image_names: Variables,
    /// The images of the running services, when they are known.
    pub running_images: Option<Vec<String>>,
    pub computer: Option<computer::Tags>,
    pub from_tag: String,
    pub previous_tag: Option<String>,
    /// Not known before a fork is fetched: its tag is its commit.
    pub to_tag: Option<String>,
    pub from_commit: Option<String>,
    pub from_branch: Option<String>,
    pub to_commit: Option<String>,
    pub restore_remote: Option<String>,
    pub steps: Vec<Step>,
    pub advice: String,
}

impl Plan {
    /// Whether the previous computer stays the one to go back to.
    fn keeps_computer_history(&self, tags: &computer::Tags) -> bool {
        !tags.source_available
            || (tags.from == tags.to && self.to_tag.as_ref() == Some(&self.from_tag))
    }

    /// The `.env` as it was before the update.
    fn revert(&self) -> Assignments {
        let previous = self.previous_tag.as_ref().unwrap_or(&self.from_tag);
        let mut assignments = vec![
            (IMAGE_TAG, self.from_tag.clone()),
            (PREVIOUS_IMAGE_TAG, previous.clone()),
        ];
        if let Some(tags) = &self.computer {
            let previous = tags.previous.clone().unwrap_or_default();
            assignments.push((COMPUTER_TAG, tags.restore.clone()));
            assignments.push((PREVIOUS_COMPUTER_TAG, previous));
        }
        assignments
    }

    /// The `.env` for the new images. `cached` is the computer image kept to go back to.
    fn pin(&self, to: &str, cached: &str) -> Assignments {
        let no_source = self
            .computer
            .as_ref()
            .is_some_and(|tags| !tags.source_available);
        let previous = if self.from_tag == to || no_source {
            self.previous_tag.as_ref().unwrap_or(&self.from_tag)
        } else {
            &self.from_tag
        };
        let mut assignments = vec![
            (IMAGE_TAG, to.to_owned()),
            (PREVIOUS_IMAGE_TAG, previous.clone()),
        ];
        if let Some(tags) = &self.computer {
            let previous = if self.keeps_computer_history(tags) {
                tags.previous.clone().unwrap_or_default()
            } else {
                cached.to_owned()
            };
            assignments.push((COMPUTER_TAG, tags.to.clone()));
            assignments.push((PREVIOUS_COMPUTER_TAG, previous));
        }
        assignments
    }
}

/// Secrets a newer Compose file needs that an older `.env` never had. One that is there stays.
fn missing_secrets(env: &str) -> Result<Assignments, Failure> {
    if read_filled(env, DATABASE_PASSWORD).is_some() {
        return Ok(Vec::new());
    }
    let mut password = [0; 16];
    getrandom::fill(&mut password).map_err(|error| Failure::new(error.to_string()))?;
    Ok(vec![(DATABASE_PASSWORD, hex::encode(password))])
}

/// An update on its way.
struct Run<'u> {
    updater: &'u Updater,
    plan: &'u Plan,
    record: Record,
    /// A git command that failed can still have changed files.
    is_checkout_moved: bool,
}

impl Run<'_> {
    async fn step(&mut self, step: &Step, variables: Variables) -> bool {
        let settings = &self.updater.settings;
        let mut variables = variables;
        if step.program == Program::Docker {
            variables.push(("COMPOSE_PROJECT_NAME", settings.project.clone()));
        }
        let args: Vec<&str> = step.args.iter().map(String::as_str).collect();
        let runner = &self.updater.runner;
        let outcome = runner
            .run(step.program, &args, limit(step.id), &variables)
            .await;
        let ok = outcome.ok;
        self.record.steps.push(StepDone::new(step, outcome));
        ok
    }

    /// Puts the files back, once. Compose must bring the old images back from the old files.
    async fn restore_checkout(&mut self) -> bool {
        if !std::mem::take(&mut self.is_checkout_moved) {
            return true;
        }
        let commit = self.plan.from_commit.as_deref();
        let Some(commit) = commit.filter(|commit| is_commit(commit)) else {
            return false;
        };
        let args = Checkout::restore_args(self.plan.from_branch.as_deref(), commit);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let label = "Restore the previous checkout";
        let step = Step::git("restore-checkout", label, &args);
        self.step(&step, Vec::new()).await
    }

    fn fail(&mut self, error: impl Into<String>) {
        self.record.error = Some(error.into());
    }

    async fn pin(&self, to: &str, cached: &str) -> Result<(), Failure> {
        let path = &self.updater.settings.env_file;
        let mut assignments = missing_secrets(&env_file::load(path).await?)?;
        assignments.extend(self.plan.pin(to, cached));
        env_file::store(path, assignments).await
    }

    /// The tag to deploy, once the checkout is at the commit to build.
    async fn target(&mut self) -> Result<Option<String>, Failure> {
        if self.plan.strategy == Strategy::Pull {
            return Ok(self.plan.to_tag.clone());
        }
        let head = self
            .updater
            .read(Program::Git, &["rev-parse", "HEAD"])
            .await;
        let commit = head.text();
        if !head.ok || !is_commit(commit) {
            return Ok(None);
        }
        self.record.to_commit = Some(commit.to_owned());
        let tag = local_tag(commit)?;
        self.record.to_tag = Some(tag.clone());
        Ok(Some(tag))
    }

    async fn compose_variables(&self, to: &str) -> Variables {
        let mut variables = self.plan.image_names.clone();
        variables.push((IMAGE_TAG, to.to_owned()));
        if let Some(tags) = &self.plan.computer {
            variables.push((COMPUTER_TAG, tags.to.clone()));
        }
        if let Some(commit) = &self.record.to_commit {
            variables.push(("GIT_SHA", commit.clone()));
        }
        let from = &self.plan.from_tag;
        let images = match &self.plan.running_images {
            Some(images) => images.clone(),
            None => reference(&self.updater.settings.image, from)
                .into_iter()
                .collect(),
        };
        // Without the list, trying again after a failed update could drop what a running release
        // still needs.
        match self.updater.deployed_migrations(&images).await {
            Some(migrations) => variables.push((DEPLOYED_MIGRATIONS, migrations)),
            None => self.updater.log.warn(
                "could not list the running release's migrations",
                &[("updater.from_tag", from.as_str().into())],
            ),
        }
        variables
    }

    /// Whether the image of the newest build is only not there yet.
    fn is_unpublished(&self, step: &Step) -> bool {
        let output = self.record.steps.last().map_or("", |step| &step.output);
        step.id == "pull"
            && self.plan.is_main
            && Regex::with_flags(NOT_YET_PUBLISHED, "i")
                .is_ok_and(|pattern| pattern.find(output).is_some())
    }

    async fn recover(&mut self, step: &Step, cached: String) {
        let plan = self.plan;
        let unpublished = self.is_unpublished(step);
        let error = if unpublished {
            "An image for the selected main build is unavailable. It may still be publishing."
                .into()
        } else {
            format!("{} failed.", step.label)
        };
        let checkout_restored = self.restore_checkout().await;
        let path = &self.updater.settings.env_file;
        let env_restored = env_file::store(path, plan.revert()).await.is_ok();
        let or = |restored: &'static str, not: &'static str| {
            if env_restored { restored } else { not }
        };
        let from = &plan.from_tag;
        self.record.advice = if step.id != "recreate" {
            let next = if unpublished && env_restored {
                "Try again in a few minutes."
            } else {
                "Read the failed step output before retrying."
            };
            let env = or(
                ", and the prior environment pin was restored",
                ", but the prior environment pin could not be restored",
            );
            format!("{error} No service was recreated{env}. {next}")
        } else if !plan.can_recover {
            self.record.restart = Restart::Manual;
            let env = or("", "; environment pins also need repair");
            format!(
                "{error} Reconciliation failed without a distinct, uniform previous release to restore. The failed target was not retried as recovery. Manual intervention is required{env}."
            )
        } else {
            let mut variables = plan.image_names.clone();
            variables.push((IMAGE_TAG, from.clone()));
            if plan.computer.is_some() {
                variables.push((COMPUTER_TAG, cached));
            }
            let step = recover(&self.updater.settings, from);
            if checkout_restored && self.step(&step, variables).await {
                self.record.restart = Restart::NotRequired;
                let env = or(
                    " and its environment pin",
                    ", but could not restore the environment pin",
                );
                format!(
                    "{error} The updater restored the previously running {from} image{env}. Read the failed step output before retrying."
                )
            } else {
                self.record.restart = Restart::Manual;
                let failed = if checkout_restored {
                    "also failed"
                } else {
                    "was skipped because the previous checkout could not be restored"
                };
                let env = or("", ", and the environment pin could not be restored");
                format!(
                    "{error} Automatic recovery to {from} {failed}{env}. The runtime may contain a mix of versions; use the recorded commands to recover it manually."
                )
            }
        };
        self.fail(error);
    }

    async fn steps(&mut self, cached: String) -> Result<(), Failure> {
        let plan = self.plan;
        let is_git = |step: &&Step| step.program == Program::Git;
        for step in plan.steps.iter().filter(is_git) {
            self.is_checkout_moved |= matches!(step.id, "checkout" | "merge");
            if !self.step(step, Vec::new()).await {
                self.fail(format!("{} failed.", step.label));
                return Ok(());
            }
        }
        let Some(to) = self.target().await? else {
            self.fail("Could not read the commit to build.");
            return Ok(());
        };
        if self.pin(&to, &cached).await.is_err() {
            let error = "Could not persist the target image tag in the deployment environment.";
            self.fail(error);
            self.record.advice = format!("{error} Nothing was recreated.");
            return Ok(());
        }
        let variables = self.compose_variables(&to).await;
        for step in plan.steps.iter().filter(|step| !is_git(step)) {
            if !self.step(step, variables.clone()).await {
                self.recover(step, cached).await;
                return Ok(());
            }
        }
        self.record.ok = true;
        self.record.restart = Restart::Recreated;
        let updater = self.updater;
        let prune = async {
            let env = env_file::load(&updater.settings.env_file).await?;
            updater
                .prune(&env_file::assign(&env, &plan.image_names)?)
                .await
        };
        updater
            .log
            .best_effort("prune obsolete update images", prune)
            .await;
        Ok(())
    }

    /// Undoes what the failed update changed in the checkout.
    async fn clean_up(&mut self) {
        if !self.restore_checkout().await {
            self.record.advice.push_str(
                " The previous checkout also could not be restored; fix it before retrying.",
            );
        }
        if let Some(url) = &self.plan.restore_remote {
            let label = format!("Restore the previous {REMOTE} remote");
            let step = set_remote("restore-remote", label, url);
            if !self.step(&step, Vec::new()).await {
                self.record.advice.push_str(
                    " The previous Git remote also could not be restored; fix it before retrying.",
                );
            }
        }
    }
}

impl Updater {
    /// Pins the new tag, runs the steps, and takes the tag back when one fails, so the `.env` never
    /// names an image that is not here.
    pub async fn execute(&self, plan: Plan) -> Result<Record, Failure> {
        let mut cached = String::new();
        if let Some(tags) = &plan.computer {
            cached.clone_from(&tags.from);
            if !plan.keeps_computer_history(tags) {
                let env = env_file::load(&self.settings.env_file).await?;
                let env = env_file::assign(&env, &plan.image_names)?;
                cached = self.cache_computer(&env, &tags.from).await?;
            }
        }
        let record = Record {
            from_commit: plan.from_commit.clone(),
            to_commit: plan.to_commit.clone(),
            from_tag: Some(plan.from_tag.clone()),
            to_tag: plan.to_tag.clone(),
            strategy: Some(plan.strategy),
            advice: plan.advice.clone(),
            ..Record::new(&plan.repo_url, &plan.branch)
        };
        let mut run = Run {
            updater: self,
            plan: &plan,
            record,
            is_checkout_moved: false,
        };
        let done = run.steps(cached).await;
        if !run.record.ok {
            run.clean_up().await;
        }
        done?;
        run.record.finished_at = Some(now());
        Ok(run.record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_up_only_a_missing_password() {
        let made = |env| missing_secrets(env).unwrap();
        let (first, second) = (made("A=1"), made("POSTGRES_APP_PASSWORD="));
        assert_eq!(first[0].1.len(), 32);
        assert_ne!(first, second);
        assert!(made("export POSTGRES_APP_PASSWORD='x'").is_empty());
    }
}
