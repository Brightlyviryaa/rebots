//! The deployment's git checkout, which only the updates that build a fork change.

use serde_json::{Value, json};

use rakazo_core::js::{is_space, trim, trim_end};

use rakazo_core::failure::Failure;

use crate::Updater;
use crate::command::{Outcome, Program};
use crate::compose::REMOTE;
use crate::refused;
use crate::request;

/// A Windows checkout ends its lines with CR LF, which is no change of its own.
const QUIET: [&str; 3] = ["--no-optional-locks", "-c", "core.autocrlf=true"];

#[derive(Default)]
pub struct Checkout {
    pub present: bool,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub remote_url: Option<String>,
    pub dirty_paths: Vec<String>,
}

fn paths(outcome: &Outcome) -> impl Iterator<Item = String> {
    let listed = if outcome.ok {
        outcome.stdout.as_str()
    } else {
        ""
    };
    let paths = listed.split('\n').map(trim).filter(|path| !path.is_empty());
    paths.map(str::to_owned)
}

/// The paths `git status --porcelain` lists, after its two letters and a space.
fn changed(status: &Outcome) -> Vec<String> {
    let listed = if status.ok {
        status.stdout.as_str()
    } else {
        ""
    };
    let paths = listed
        .split('\n')
        .map(trim_end)
        .filter_map(|line| {
            line.char_indices()
                .nth(3)
                .and_then(|(at, _)| line.get(at..))
        })
        .map(trim)
        .filter(|path| !path.is_empty());
    paths.map(str::to_owned).collect()
}

fn text(outcome: &Outcome) -> Option<String> {
    outcome.ok.then(|| outcome.text().to_owned())
}

impl Checkout {
    pub fn is_dirty(&self) -> bool {
        !self.dirty_paths.is_empty()
    }

    pub fn json(&self) -> Value {
        json!({
            "present": self.present,
            "commit": self.commit,
            "branch": self.branch,
            "remoteUrl": self.remote_url,
            "dirty": self.is_dirty(),
            "dirtyPaths": self.dirty_paths,
        })
    }

    /// What puts the files back as they were before an update. A checkout on no branch stays on
    /// none, so this never moves the branch that was updated to.
    pub fn restore_args(branch: Option<&str>, commit: &str) -> Vec<String> {
        let named = branch.filter(|branch| *branch != "HEAD");
        let args = match named.map(request::branch) {
            Some(Ok(branch)) => vec!["checkout".into(), "-B".into(), branch],
            _ => vec!["checkout".into(), "--detach".into()],
        };
        args.into_iter().chain([commit.to_owned()]).collect()
    }
}

impl Updater {
    async fn git_diff(&self, own: &[&str]) -> Outcome {
        let args = [&QUIET[..], &["diff"], own].concat();
        self.read(Program::Git, &args).await
    }

    pub async fn checkout(&self) -> Checkout {
        let git = format!("{}/.git", self.settings.folder.trim_end_matches('/'));
        if tokio::fs::metadata(git).await.is_err() {
            return Checkout::default();
        }
        let status = [
            &QUIET[..],
            &["status", "--porcelain", "--untracked-files=no"],
        ]
        .concat();
        let (head, branch, remote, status, untracked) = tokio::join!(
            self.read(Program::Git, &["rev-parse", "HEAD"]),
            self.read(Program::Git, &["rev-parse", "--abbrev-ref", "HEAD"]),
            self.read(Program::Git, &["remote", "get-url", REMOTE]),
            self.read(Program::Git, &status),
            // Compose would copy an untracked file into a build.
            self.read(
                Program::Git,
                &[
                    "--no-optional-locks",
                    "ls-files",
                    "--others",
                    "--exclude-standard"
                ]
            ),
        );
        let mut dirty = changed(&status);
        if !dirty.is_empty() {
            let content = ["--name-only", "--ignore-cr-at-eol"];
            let staged = ["--cached", "--name-only", "--ignore-cr-at-eol"];
            let (worktree, index) = tokio::join!(self.git_diff(&content), self.git_diff(&staged));
            // What git's status lists counts when its contents could not be compared.
            if worktree.ok && index.ok {
                dirty = paths(&worktree).chain(paths(&index)).collect();
            }
        }
        let mut dirty_paths: Vec<String> = Vec::new();
        for path in dirty.into_iter().chain(paths(&untracked)) {
            if !dirty_paths.contains(&path) {
                dirty_paths.push(path);
            }
        }
        if !status.ok || !untracked.ok {
            dirty_paths = vec!["(the updater could not verify the checkout state)".into()];
        }
        Checkout {
            present: true,
            commit: text(&head),
            branch: text(&branch),
            remote_url: text(&remote),
            dirty_paths,
        }
    }

    /// The newest commit of a branch, asked of the remote so that a plan changes nothing here.
    pub async fn remote_head(&self, url: &str, branch: &str) -> Result<String, Failure> {
        let name = format!("refs/heads/{branch}");
        let args = ["ls-remote", "--heads", "--", url, &name];
        let listed = self.fetch(&args).await;
        if !listed.ok {
            return Err(refused(format!("Could not read {branch} from {url}.")));
        }
        // Git also lists `feature/main` when it is asked for `main`.
        let commit = listed.stdout.split('\n').find_map(|line| {
            let mut words = line.split(is_space).filter(|word| !word.is_empty());
            let commit = words.next()?;
            (words.next() == Some(&name)).then_some(commit)
        });
        match commit.filter(|commit| request::is_commit(commit)) {
            Some(commit) => Ok(commit.to_owned()),
            None => Err(refused(format!("{url} has no branch called {branch}."))),
        }
    }
}
