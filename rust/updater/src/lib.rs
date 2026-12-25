//! Applies updates to a Compose deployment from outside the containers it replaces.
//!
//! It holds the Docker socket, which is as good as root on the host. So it takes a repository and a
//! branch and nothing else, checks both itself, and runs only `git` and `docker`.

mod checkout;
mod command;
mod compose;
mod computer;
mod env_file;
mod execute;
mod images;
mod migrations;
mod prune;
mod record;
mod request;
pub mod routes;
mod runtime;
pub mod schedule;
pub mod settings;
mod update;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use tokio_util::task::TaskTracker;

use command::{Outcome, Program, Runner};
use record::Record;
use settings::Settings;

const READ_LIMIT: Duration = Duration::from_secs(120);
const REMOTE_LIMIT: Duration = Duration::from_secs(30);
/// Asking a remote repository.
const FETCH_LIMIT: Duration = Duration::from_secs(180);

const REFUSED: &str = "UpdateRefused";

/// Why an update will not be done, which the caller is told as a bad request.
fn refused(message: impl Into<String>) -> Failure {
    Failure::named(REFUSED, message)
}

/// Lets one piece of work at a time through, until it is dropped.
struct Turn(Arc<AtomicBool>);

impl Turn {
    fn take(flag: &Arc<AtomicBool>, taken: &str) -> Result<Self, Failure> {
        if flag.swap(true, Ordering::AcqRel) {
            return Err(refused(taken));
        }
        Ok(Self(flag.clone()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Updater {
    pub settings: Settings,
    runner: Runner,
    log: Logger,
    updating: Arc<AtomicBool>,
    planning: Arc<AtomicBool>,
    /// Outlives the API's restart, so its settings page can still show how an update went.
    last_run: Mutex<Option<Record>>,
    /// Every plan and update that runs, whether or not its caller still waits.
    work: TaskTracker,
}

impl Updater {
    pub fn new(settings: Settings, env: &dyn Fn(&str) -> Option<String>, log: Logger) -> Arc<Self> {
        Arc::new(Self {
            runner: Runner::new(&settings.folder, env),
            settings,
            log,
            updating: Arc::default(),
            planning: Arc::default(),
            last_run: Mutex::default(),
            work: TaskTracker::new(),
        })
    }

    fn update_turn(&self) -> Result<Turn, Failure> {
        Turn::take(&self.updating, "An update is already running.")
    }

    fn remember(&self, record: Record) -> Record {
        *hold(&self.last_run) = Some(record.clone());
        record
    }

    /// Runs the one piece of work `turn` stands for.
    async fn finish<T>(&self, turn: Turn, work: impl Future<Output = T>) -> T {
        let _turn = turn;
        self.work.track_future(work).await
    }

    /// Waits for the updates that run.
    pub async fn settled(&self) {
        self.work.close();
        self.work.wait().await;
    }

    /// Runs a command that changes nothing.
    async fn read(&self, program: Program, args: &[&str]) -> Outcome {
        self.runner.run(program, args, READ_LIMIT, &[]).await
    }

    async fn docker(&self, args: &[&str]) -> Outcome {
        self.read(Program::Docker, args).await
    }

    /// Asks a remote repository, without changing the checkout.
    async fn fetch(&self, args: &[&str]) -> Outcome {
        self.runner.run(Program::Git, args, FETCH_LIMIT, &[]).await
    }
}
