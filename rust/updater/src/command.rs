//! Runs `git` and `docker`, and nothing else, each with its arguments as a list. A repository
//! address or a branch reaches git as one argument, so no text a caller sends becomes part of a
//! command line.

use std::collections::HashMap;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use rakazo_core::js::{length, suffix, trim_end};
use rakazo_core::logging::error_code;
use rustix::process::{Pid, Signal, kill_process};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

/// What a caller is shown of a command's output.
const MAX_STEP_OUTPUT: usize = 8_000;
/// What is kept of each of a command's two outputs.
const MAX_KEPT: usize = 8 * 1024 * 1024;
const READ: usize = 64 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;
/// Room for downloading and unpacking images.
const FREE_BEFORE: u64 = 8;
/// What the database keeps before Compose may replace a service.
const FREE_AFTER: u64 = 3;
/// Connections and Docker's own settings. A command never gets the secrets of this service.
const PASSED_ON: [&str; 16] = [
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "DOCKER_HOST",
    "DOCKER_CONFIG",
    "DOCKER_TLS_VERIFY",
    "DOCKER_CERT_PATH",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Git,
    Docker,
}

impl Program {
    fn name(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Docker => "docker",
        }
    }
}

/// Variables a command gets on top of the ones every command has.
pub type Variables = Vec<(&'static str, String)>;

#[derive(Debug, Default)]
pub struct Outcome {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    /// The end of both outputs, and why the command failed.
    pub output: String,
}

impl Outcome {
    fn refused(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            ..Self::default()
        }
    }

    /// The output without the spaces around it.
    pub fn text(&self) -> &str {
        rakazo_core::js::trim(&self.stdout)
    }

    /// The words of the output.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.stdout
            .split(rakazo_core::js::is_space)
            .filter(|word| !word.is_empty())
    }
}

pub fn truncate(text: &str) -> String {
    let text = trim_end(text);
    if length(text) <= MAX_STEP_OUTPUT {
        text.to_owned()
    } else {
        format!("…{}", suffix(text, MAX_STEP_OUTPUT))
    }
}

pub struct Runner {
    folder: String,
    environment: HashMap<&'static str, String>,
}

enum Ended {
    Closed,
    Late,
    TooLong(&'static str),
}

/// Keeps what a command writes. Fails when that is too much.
async fn keep(from: Option<impl AsyncRead + Unpin>, into: &mut Vec<u8>) -> Result<(), ()> {
    let Some(mut from) = from else {
        return Ok(());
    };
    loop {
        into.reserve(READ);
        match from.read_buf(into).await {
            Ok(0) | Err(_) => return Ok(()),
            Ok(_) if into.len() > MAX_KEPT => {
                into.truncate(MAX_KEPT);
                return Err(());
            }
            Ok(_) => {}
        }
    }
}

/// Copies only what is not valid text already: an output can be megabytes.
fn text_of(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// Asks a command to end. Compose stops its own work when asked, so it is never forced.
fn stop(child: &Child) {
    let pid = child.id().and_then(|id| i32::try_from(id).ok());
    if let Some(pid) = pid.and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::TERM);
    }
}

fn signal_name(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    let Some(number) = status.signal() else {
        return "killed".into();
    };
    match number {
        9 => "SIGKILL".into(),
        15 => "SIGTERM".into(),
        other => format!("signal {other}"),
    }
}

impl Runner {
    /// Runs commands in the deployment's folder.
    pub fn new(folder: &str, env: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut environment: HashMap<_, _> = PASSED_ON
            .into_iter()
            .filter_map(|name| Some((name, env(name)?)))
            .collect();
        environment.extend(
            [
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_ASKPASS", "true"),
                ("CI", "1"),
                // Git refuses a checkout that another user owns, and the deployment's usually is.
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "safe.directory"),
                ("GIT_CONFIG_VALUE_0", folder),
            ]
            .map(|(name, value)| (name, value.to_owned())),
        );
        Self {
            folder: folder.to_owned(),
            environment,
        }
    }

    async fn execute(
        &self,
        program: Program,
        args: &[&str],
        limit: Duration,
        variables: &[(&'static str, String)],
    ) -> Outcome {
        let name = program.name();
        let own = variables
            .iter()
            .filter(|(name, _)| !self.environment.contains_key(name));
        let child = Command::new(name)
            .args(args)
            .current_dir(&self.folder)
            .env_clear()
            .envs(&self.environment)
            .envs(own.map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                return Outcome::refused(format!("spawn {name} {}", error_code(&error)));
            }
        };
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let out = keep(child.stdout.take(), &mut stdout);
        let err = keep(child.stderr.take(), &mut stderr);
        let work = async {
            let out = async { out.await.map_err(|()| "stdout") };
            let err = async { err.await.map_err(|()| "stderr") };
            tokio::try_join!(out, err)?;
            Ok(child.wait().await)
        };
        let ended = match tokio::time::timeout(limit, work).await {
            Ok(Ok(_)) => Ended::Closed,
            Ok(Err(which)) => Ended::TooLong(which),
            Err(_) => Ended::Late,
        };
        if !matches!(ended, Ended::Closed) {
            stop(&child);
        }
        // Gives what an earlier wait found.
        let status = child.wait().await;
        let (stdout, stderr) = (text_of(stdout), text_of(stderr));
        let output = truncate(&format!("{stdout}{stderr}"));
        let status = match status {
            Ok(status) => status,
            Err(error) => return Outcome::refused(error.to_string()),
        };
        let reason = match ended {
            Ended::TooLong(which) => format!("{which} maxBuffer length exceeded"),
            _ if status.success() => {
                return Outcome {
                    ok: true,
                    exit_code: Some(0),
                    stdout,
                    output,
                };
            }
            Ended::Late => format!(
                "Timed out after {}ms ({}).",
                limit.as_millis(),
                signal_name(status)
            ),
            Ended::Closed => format!("Command failed: {name} {}\n{stderr}", args.join(" ")),
        };
        let all = if output.is_empty() {
            reason
        } else {
            format!("{output}\n{reason}")
        };
        Outcome {
            ok: false,
            exit_code: match ended {
                Ended::TooLong(_) => None,
                _ => status.code(),
            },
            stdout,
            output: truncate(&all),
        }
    }

    pub async fn run(
        &self,
        program: Program,
        args: &[&str],
        limit: Duration,
        variables: &[(&'static str, String)],
    ) -> Outcome {
        let fills = match program {
            Program::Docker => Fills::of(args),
            Program::Git => Fills::Nothing,
        };
        if fills != Fills::Nothing
            && let Some(refusal) = reserve_refusal(free_bytes().await, FREE_BEFORE)
        {
            return Outcome::refused(refusal);
        }
        let outcome = self.execute(program, args, limit, variables).await;
        if fills == Fills::Pulls
            && outcome.ok
            && let Some(refusal) = reserve_refusal(free_bytes().await, FREE_AFTER)
        {
            return Outcome::refused(refusal);
        }
        outcome
    }
}

/// How a Docker command takes up disk space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fills {
    Nothing,
    Pulls,
    Builds,
}

impl Fills {
    /// Compose's own options, each with a value, come before its command: a project named `pull`
    /// does not download anything.
    fn of(args: &[&str]) -> Self {
        let mut rest = args;
        if let Some((&"compose", after)) = rest.split_first() {
            rest = after;
            while rest.first().is_some_and(|arg| arg.starts_with('-')) {
                rest = rest.get(2..).unwrap_or_default();
            }
        }
        match rest.first() {
            Some(&"pull") => Self::Pulls,
            Some(&"up") if args.contains(&"--build") => Self::Builds,
            _ => Self::Nothing,
        }
    }
}

/// The container's own root shares a disk with the images on a Compose host.
async fn free_bytes() -> Option<u64> {
    let read = tokio::task::spawn_blocking(|| rustix::fs::statfs("/"));
    let stat = read.await.ok()?.ok()?;
    stat.f_bavail.checked_mul(u64::try_from(stat.f_bsize).ok()?)
}

fn reserve_refusal(free: Option<u64>, gib: u64) -> Option<String> {
    match free {
        Some(free) if free >= gib * GIB => None,
        Some(_) => Some(format!(
            "Update deferred. Docker needs at least {gib} GiB free."
        )),
        None => Some("Could not check free disk space for the update.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn knows_what_takes_up_disk_space() {
        let of = |line: &str| Fills::of(&line.split(' ').collect::<Vec<_>>());
        assert_eq!(of("pull image:tag"), Fills::Pulls);
        assert_eq!(of("compose -p pull --file a pull api"), Fills::Pulls);
        assert_eq!(
            of("compose -p pull --file a up --no-build api"),
            Fills::Nothing
        );
        assert_eq!(of("compose -p x up --detach --build api"), Fills::Builds);
        assert_eq!(of("image inspect pull"), Fills::Nothing);
        assert_eq!(reserve_refusal(Some(8 * GIB), 8), None);
        assert!(reserve_refusal(Some(8 * GIB - 1), 8).is_some());
        assert!(reserve_refusal(None, 8).is_some());
    }

    #[tokio::test]
    async fn ends_commands_that_take_or_write_too_much() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("git");
        let script = "#!/bin/sh\ncase $1 in\nslow) echo begun; exec sleep 60;;\nloud) exec yes;;\nenv) env;;\nesac\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", folder.path().display());
        let env = |name: &str| match name {
            "PATH" => Some(path.clone()),
            "RAKAZO_UPDATER_TOKEN" => Some("hidden".into()),
            _ => None,
        };
        let runner = Runner::new(folder.path().to_str().unwrap(), &env);
        let run = async |what, limit, variables: Variables| {
            let limit = Duration::from_millis(limit);
            runner.run(Program::Git, &[what], limit, &variables).await
        };
        let slow = run("slow", 300, Vec::new()).await;
        assert!(!slow.ok);
        assert_eq!(slow.output, "begun\nTimed out after 300ms (SIGTERM).");
        let loud = run("loud", 30_000, Vec::new()).await;
        assert!(loud.output.ends_with("stdout maxBuffer length exceeded"));
        assert_eq!(loud.stdout.len(), MAX_KEPT);
        let variables = vec![
            ("GIT_SHA", "1".to_owned()),
            ("GIT_ASKPASS", "evil".to_owned()),
        ];
        let shown = run("env", 30_000, variables).await.stdout;
        assert!(shown.contains("GIT_SHA=1\n") && shown.contains("GIT_ASKPASS=true\n"));
        assert!(!shown.contains("hidden"));
        std::fs::remove_file(&program).unwrap();
        let path = folder.path().to_str().unwrap();
        let env = |name: &str| (name == "PATH").then(|| path.to_owned());
        let gone = Runner::new(path, &env);
        let gone = gone.run(Program::Git, &[], Duration::from_secs(1), &[]);
        assert_eq!(gone.await.output, "spawn git ENOENT");
    }
}
