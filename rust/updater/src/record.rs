//! What one update did, as the API shows it.

use std::time::SystemTime;

use rakazo_core::logging::iso_timestamp;
use serde_json::{Value, json};

use crate::command::Outcome;
use crate::compose::Step;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// Published images are downloaded.
    Pull,
    /// A fork is built where it runs.
    Build,
}

impl Strategy {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pull => "pull",
            Self::Build => "build",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    Recreated,
    Manual,
    NotRequired,
}

impl Restart {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recreated => "recreated",
            Self::Manual => "manual",
            Self::NotRequired => "not-required",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StepDone {
    id: &'static str,
    pub label: String,
    pub ok: bool,
    exit_code: Option<i32>,
    pub output: String,
}

impl StepDone {
    pub fn new(step: &Step, outcome: Outcome) -> Self {
        Self {
            id: step.id,
            label: step.label.clone(),
            ok: outcome.ok,
            exit_code: outcome.exit_code,
            output: outcome.output,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    pub started_at: String,
    pub finished_at: Option<String>,
    pub ok: bool,
    pub from_commit: Option<String>,
    pub to_commit: Option<String>,
    pub from_tag: Option<String>,
    pub to_tag: Option<String>,
    pub strategy: Option<Strategy>,
    pub repo_url: String,
    pub branch: String,
    pub restart: Restart,
    pub advice: String,
    pub error: Option<String>,
    pub steps: Vec<StepDone>,
}

pub fn now() -> String {
    iso_timestamp(SystemTime::now())
}

impl Record {
    pub fn new(repo_url: &str, branch: &str) -> Self {
        Self {
            started_at: now(),
            finished_at: None,
            ok: false,
            from_commit: None,
            to_commit: None,
            from_tag: None,
            to_tag: None,
            strategy: None,
            repo_url: repo_url.to_owned(),
            branch: branch.to_owned(),
            restart: Restart::NotRequired,
            advice: String::new(),
            error: None,
            steps: Vec::new(),
        }
    }

    /// An update nobody waits for that stopped before its first step, kept to show why.
    pub fn refused(repo_url: &str, branch: &str, started_at: String, error: String) -> Self {
        Self {
            started_at,
            finished_at: Some(now()),
            error: Some(error),
            ..Self::new(repo_url, branch)
        }
    }

    pub fn up_to_date(
        repo_url: &str,
        branch: &str,
        tag: &str,
        strategy: Strategy,
        commit: Option<String>,
    ) -> Self {
        Self {
            finished_at: Some(now()),
            ok: true,
            from_commit: commit.clone(),
            to_commit: commit,
            from_tag: Some(tag.to_owned()),
            to_tag: Some(tag.to_owned()),
            strategy: Some(strategy),
            advice: format!("Already running {tag}; nothing was changed."),
            ..Self::new(repo_url, branch)
        }
    }

    pub fn json(&self) -> Value {
        let steps = self.steps.iter().map(|step| {
            json!({
                "id": step.id,
                "label": step.label,
                "ok": step.ok,
                "exitCode": step.exit_code,
                "output": step.output,
            })
        });
        json!({
            "startedAt": self.started_at,
            "finishedAt": self.finished_at,
            "ok": self.ok,
            "fromCommit": self.from_commit,
            "toCommit": self.to_commit,
            "fromTag": self.from_tag,
            "toTag": self.to_tag,
            "strategy": self.strategy.map(Strategy::name),
            "repoUrl": self.repo_url,
            "branch": self.branch,
            "restart": self.restart.name(),
            "restartAdvice": self.advice,
            "error": self.error,
            "steps": steps.collect::<Vec<_>>(),
        })
    }
}
