//! The commands of one update, in order. Migrations are not among them: Compose runs the one-shot
//! `migrate` service between stopping the old API and starting the new one.

use crate::command::Program;
use crate::request::Request;
use crate::settings::Settings;

pub const REMOTE: &str = "origin";

pub struct Step {
    pub id: &'static str,
    pub label: String,
    pub program: Program,
    pub args: Vec<String>,
}

impl Step {
    pub fn git(id: &'static str, label: impl Into<String>, args: &[&str]) -> Self {
        Self {
            id,
            label: label.into(),
            program: Program::Git,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    fn compose(
        id: &'static str,
        label: impl Into<String>,
        settings: &Settings,
        own: &[&str],
    ) -> Self {
        let mut args = vec!["compose", "-p", &settings.project];
        args.extend(["--env-file", &settings.env_file]);
        for file in &settings.compose_files {
            args.extend(["--file", file]);
        }
        args.extend(own);
        args.extend(settings.services.iter().map(String::as_str));
        Self {
            program: Program::Docker,
            ..Self::git(id, label, &args)
        }
    }
}

pub fn pull(settings: &Settings) -> Step {
    Step::compose("pull", "Download the new images", settings, &["pull"])
}

fn up(
    id: &'static str,
    label: impl Into<String>,
    settings: &Settings,
    build: &'static str,
) -> Step {
    let own = [
        "up",
        "--detach",
        "--wait",
        "--wait-timeout",
        "300",
        "--pull",
        "never",
        build,
    ];
    Step::compose(id, label, settings, &own)
}

pub fn recreate(settings: &Settings) -> Step {
    up("recreate", "Recreate the services", settings, "--no-build")
}

pub fn recover(settings: &Settings, tag: &str) -> Step {
    let label = format!("Restore the previously running {tag} image");
    up("recover", label, settings, "--no-build")
}

/// Building a fork: brings the checkout to the branch's newest commit first.
pub fn build(settings: &Settings, request: &Request, repoint: bool) -> Vec<Step> {
    let (url, branch) = (request.repo_url.as_str(), request.branch.as_str());
    let mut steps = Vec::new();
    if repoint {
        let label = "Point the checkout at the chosen repository";
        steps.push(set_remote("remote", label, url));
    }
    let label = "Fetch the latest commits";
    steps.push(Step::git("fetch", label, &["fetch", REMOTE, branch]));
    let label = format!("Check out {branch}");
    steps.push(Step::git("checkout", label, &["checkout", branch]));
    let label = "Fast-forward to the fetched commit";
    let fetched = format!("{REMOTE}/{branch}");
    steps.push(Step::git("merge", label, &["merge", "--ff-only", &fetched]));
    let label = "Build the new images and recreate the services";
    steps.push(up("recreate", label, settings, "--build"));
    steps
}

pub fn set_remote(id: &'static str, label: impl Into<String>, url: &str) -> Step {
    Step::git(id, label, &["remote", "set-url", REMOTE, url])
}
