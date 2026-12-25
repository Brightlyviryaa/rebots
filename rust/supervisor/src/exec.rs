//! Runs commands in a computer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use rakazo_core::failure::Failure;
use rakazo_core::js::number_text;
use rakazo_core::locks::hold;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::actions::{Action, observation, steps};
use crate::app::App;
use crate::computer::HOME;
use crate::desktop::Layout;
use crate::docker::{Attached, Chunk, Demuxer, Source, demux};

/// A computer whose every command fails costs one reading in this time.
const READING_INTERVAL: Duration = Duration::from_secs(60);
/// The most output kept in memory for one command.
const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const DEFAULT_ENV: [&str; 3] = [
    "DISPLAY=:1",
    "HOME=/home/rakazo",
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
];

/// When each computer's limits were last read.
#[derive(Default)]
pub struct Readings(Mutex<HashMap<String, Instant>>);

pub struct Command {
    pub argv: Vec<String>,
    pub env: Vec<String>,
    pub cwd: String,
    pub timeout_ms: Option<u64>,
    /// Given to the command with its input left open.
    pub stdin: Option<Bytes>,
    /// Ends the command's input and the wait for it.
    pub gone: Option<CancellationToken>,
}

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i64,
}

pub enum Event {
    Output(Chunk),
    Exit(i64),
}

impl Command {
    pub fn new<S: Into<String>>(argv: impl IntoIterator<Item = S>) -> Self {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            env: DEFAULT_ENV.map(str::to_owned).into(),
            cwd: HOME.into(),
            timeout_ms: None,
            stdin: None,
            gone: None,
        }
    }

    pub fn bash(script: String) -> Self {
        Self::new(["bash".to_owned(), "-c".to_owned(), script])
    }

    pub fn timeout_ms(self, timeout: u64) -> Self {
        Self {
            timeout_ms: Some(timeout),
            ..self
        }
    }

    pub fn env(self, env: Vec<String>) -> Self {
        Self { env, ..self }
    }
}

impl Output {
    /// Its stderr as a failure, or `otherwise` when it said nothing.
    pub fn failure(&self, otherwise: &str) -> Failure {
        Failure::new(if self.stderr.is_empty() {
            otherwise
        } else {
            &self.stderr
        })
    }

    pub fn succeeded(self, otherwise: &str) -> Result<Self, Failure> {
        if self.code == 0 {
            Ok(self)
        } else {
            Err(self.failure(otherwise))
        }
    }
}

/// The variables of the bot's commands and the user's terminal. Without a screen, `DISPLAY` is
/// cleared so a graphical command fails instead of using another bot's.
pub fn command_env(layout: Option<Layout>) -> Vec<String> {
    let mut env = match layout {
        Some(layout) => vec![
            format!("DISPLAY={}", layout.display()),
            format!("RAKAZO_CDP_PORT={}", layout.debug_port()),
        ],
        None => vec!["DISPLAY=".into()],
    };
    env.extend(crate::computer::create::BASE_ENV.map(str::to_owned));
    env
}

/// Runs `argv` with a time limit. A command that itself exits with 124, which is also how `timeout`
/// says that time ran out, leaves the marker.
fn limited(argv: Vec<String>, timeout_ms: u64, marker: &str) -> Vec<String> {
    #[allow(clippy::cast_precision_loss)]
    let seconds = number_text(timeout_ms as f64 / 1_000.0);
    let mut limited: Vec<String> = [
        "timeout",
        "--kill-after=1s",
        &format!("{seconds}s"),
        "sh",
        "-c",
        r#""$@"; status=$?; if [ "$status" -eq 124 ]; then : > "$0"; fi; exit "$status""#,
        marker,
    ]
    .map(str::to_owned)
    .into();
    limited.extend(argv);
    limited
}

/// Where a command's output goes.
enum Sink<'s> {
    Kept(BytesMut),
    Sent {
        demuxer: Box<Demuxer>,
        events: &'s mpsc::Sender<Event>,
        /// Whether stderr has text that does not end its line.
        open_line: bool,
    },
}

impl Sink<'_> {
    async fn send(&mut self, chunks: Vec<Chunk>) {
        let Self::Sent {
            events, open_line, ..
        } = self
        else {
            return;
        };
        for chunk in chunks.into_iter().filter(|chunk| !chunk.text.is_empty()) {
            if chunk.source == Source::Stderr {
                *open_line = !chunk.text.ends_with('\n');
            }
            // A reader that left stops nothing: the command runs to its end.
            let _ = events.send(Event::Output(chunk)).await;
        }
    }

    async fn take(&mut self, piece: Bytes) -> Result<(), Failure> {
        let chunks = match self {
            Self::Kept(kept) => {
                if kept.len() + piece.len() > MAX_OUTPUT_BYTES {
                    return Err(Failure::new(format!(
                        "command output exceeds {MAX_OUTPUT_BYTES} bytes"
                    )));
                }
                kept.extend_from_slice(&piece);
                return Ok(());
            }
            Self::Sent { demuxer, .. } => demuxer.push(&piece)?,
        };
        self.send(chunks).await;
        Ok(())
    }

    async fn drain(&mut self, mut attached: Attached, stdin: Option<Bytes>) -> Result<(), Failure> {
        let feeding = attached.feed(stdin.unwrap_or_default(), false);
        let read = async {
            while let Some(piece) = attached.next().await? {
                self.take(piece).await?;
            }
            if let Self::Sent { demuxer, .. } = self {
                let rest = demuxer.finish()?;
                self.send(rest).await;
            }
            Ok(())
        };
        tokio::select! {
            read = read => read,
            () = feeding => Ok(()),
        }
    }
}

impl App {
    /// Reads the limits of a computer whose command failed: at its process or memory limit,
    /// commands fail without naming it.
    fn warn_near_limits(self: &Arc<Self>, id: &str) {
        {
            let mut readings = hold(&self.readings.0);
            readings.retain(|_, at| at.elapsed() < READING_INTERVAL);
            if readings.contains_key(id) {
                return;
            }
            readings.insert(id.to_owned(), Instant::now());
        }
        let (app, id) = (self.clone(), id.to_owned());
        Self::spawn(async move {
            let reading = app.report_near_limits(&id);
            let label = "read a computer's resource limits";
            app.log.best_effort(label, reading).await;
        });
    }

    async fn report_near_limits(&self, id: &str) -> Result<(), Failure> {
        let stats = self.docker.stats(id).await?;
        let count = |pointer| stats.pointer(pointer).and_then(Value::as_u64);
        let near = |current: u64, limit: u64| {
            #[allow(clippy::cast_precision_loss)]
            let share = current as f64 / limit as f64;
            limit > 0 && share >= 0.9
        };
        let current = count("/pids_stats/current").unwrap_or(0);
        let limit = count("/pids_stats/limit").unwrap_or(0);
        if near(current, limit) {
            let fields = [
                ("container.id", id.into()),
                ("pids.current", current.into()),
                ("pids.limit", limit.into()),
            ];
            self.log.warn("computer.pids_near_limit", &fields);
        }
        // The kernel frees idle file cache before it kills a process for memory. Docker names it
        // `total_inactive_file` on cgroup v1 and `inactive_file` on v2.
        let idle = count("/memory_stats/stats/total_inactive_file")
            .or_else(|| count("/memory_stats/stats/inactive_file"));
        let used = count("/memory_stats/usage").unwrap_or(0);
        let current = used.saturating_sub(idle.unwrap_or(0));
        let limit = count("/memory_stats/limit").unwrap_or(0);
        if near(current, limit) {
            let fields = [
                ("container.id", id.into()),
                ("memory.current", current.into()),
                ("memory.limit", limit.into()),
            ];
            self.log.warn("computer.memory_near_limit", &fields);
        }
        Ok(())
    }

    /// Runs a command and returns its exit code and, when its time ran out, a note about that.
    async fn execute(
        &self,
        id: &str,
        command: Command,
        sink: &mut Sink<'_>,
    ) -> Result<(i64, bool), Failure> {
        let marker = command
            .timeout_ms
            .map(|_| format!("/tmp/rakazo-command-{}.completed-124", Uuid::new_v4()));
        let argv = match (command.timeout_ms, &marker) {
            (Some(timeout), Some(marker)) => limited(command.argv, timeout, marker),
            _ => command.argv,
        };
        let stdin = command.gone.is_some();
        let mut options = json!({ "Cmd": argv, "AttachStdout": true, "AttachStderr": true });
        if let Some(options) = options.as_object_mut() {
            if stdin {
                options.insert("AttachStdin".into(), true.into());
            }
            options.insert("WorkingDir".into(), command.cwd.into());
            options.insert("Env".into(), command.env.into());
        }
        let exec = self.docker.create_exec(id, &options).await?;
        let attached = self.docker.start_exec(&exec, stdin).await?;
        sink.drain(attached, command.stdin).await?;
        let code = self.docker.exec_status(&exec).await?;
        let Some(marker) = marker.filter(|_| code == 124) else {
            return Ok((code, false));
        };
        let script = r#"if [ -f "$0" ]; then rm -f "$0"; exit 0; fi; exit 1"#;
        let check = Command::new(["sh", "-c", script, &marker]);
        let mut unused = Sink::Kept(BytesMut::new());
        let own = Box::pin(self.execute(id, check, &mut unused)).await?;
        Ok((code, own.0 != 0))
    }

    /// Runs a command and warns when it failed at one of the computer's limits.
    async fn watched(
        self: &Arc<Self>,
        id: &str,
        command: Command,
        sink: &mut Sink<'_>,
    ) -> Result<(i64, bool), Failure> {
        let done = match command.gone.clone() {
            None => self.execute(id, command, sink).await,
            Some(gone) => tokio::select! {
                biased;
                () = gone.cancelled() => Err(Failure::aborted()),
                done = self.execute(id, command, sink) => done,
            },
        };
        if !matches!(done, Ok((0, _))) {
            self.warn_near_limits(id);
        }
        done
    }

    pub async fn run(self: &Arc<Self>, id: &str, command: Command) -> Result<Output, Failure> {
        let timeout_ms = command.timeout_ms.unwrap_or(0);
        let mut sink = Sink::Kept(BytesMut::new());
        let (code, timed_out) = self.watched(id, command, &mut sink).await?;
        let kept = match sink {
            Sink::Kept(kept) => kept.freeze(),
            Sink::Sent { .. } => Bytes::new(),
        };
        let (stdout, mut stderr) = demux(kept);
        if timed_out {
            let open_line = !stderr.is_empty() && !stderr.ends_with('\n');
            stderr.push_str(&timeout_note(open_line, timeout_ms));
        }
        Ok(Output {
            stdout,
            stderr,
            code,
        })
    }

    /// Runs a command and sends its output while it runs. The command waits for a slow reader.
    pub async fn stream(
        self: &Arc<Self>,
        id: &str,
        command: Command,
        events: &mpsc::Sender<Event>,
    ) -> Result<(), Failure> {
        let timeout_ms = command.timeout_ms.unwrap_or(0);
        let mut sink = Sink::Sent {
            demuxer: Box::default(),
            events,
            open_line: false,
        };
        let (code, timed_out) = self.watched(id, command, &mut sink).await?;
        if let (true, Sink::Sent { open_line, .. }) = (timed_out, &sink) {
            let text = timeout_note(*open_line, timeout_ms);
            let source = Source::Stderr;
            let _ = events.send(Event::Output(Chunk { source, text })).await;
        }
        let _ = events.send(Event::Exit(code)).await;
        Ok(())
    }

    /// Does actions one command at a time, for computers whose control service cannot.
    pub async fn apply(
        self: &Arc<Self>,
        id: &str,
        actions: &[Action],
        layout: Layout,
        profile: &str,
    ) -> Result<(), Failure> {
        const SCRIPT: &str = "import json, subprocess, sys, time
for step in json.loads(sys.argv[1]):
  if 'waitMs' in step: time.sleep(step['waitMs'] / 1000)
  else:
    result = subprocess.run(step['argv'])
    if result.returncode: sys.exit(result.returncode)";
        let steps = steps(actions, layout, profile)?.to_string();
        let done = self.run(id, Command::new(["python3", "-c", SCRIPT, &steps]));
        done.await?.succeeded("computer action failed").map(drop)
    }

    pub async fn observe(self: &Arc<Self>, id: &str, layout: Layout) -> Result<Value, Failure> {
        let script = [
            "set -e",
            &format!("export DISPLAY={}", layout.display()),
            r#"printf "GEOM %s\n" "$(xdotool getdisplaygeometry 2>/dev/null || echo 1280 800)""#,
            r#"printf "CURSOR %s\n" "$(xdotool getmouselocation --shell 2>/dev/null | tr "\n" " " || true)""#,
            r#"wid="$(xdotool getactivewindow 2>/dev/null || true)""#,
            r#"printf "WINDOW %s\n" "$wid""#,
            r#"printf "TITLE %s\n" "$(test -n "$wid" && xdotool getwindowname "$wid" 2>/dev/null || true)""#,
            r#"printf "IMAGE ""#,
            "import -window root png:- 2>/dev/null | base64 -w0",
            r#"printf "\n""#,
        ]
        .join("; ");
        let seen = self.run(id, Command::new(["bash", "-lc", &script])).await?;
        observation(&seen.succeeded("screen capture failed")?.stdout)
    }

    pub async fn write_file(
        self: &Arc<Self>,
        id: &str,
        target: &str,
        content: Bytes,
        executable: bool,
    ) -> Result<(), Failure> {
        let written = self.write(id, target, content, executable).await;
        if written.is_err() {
            self.warn_near_limits(id);
        }
        written
    }

    async fn write(
        &self,
        id: &str,
        target: &str,
        content: Bytes,
        executable: bool,
    ) -> Result<(), Failure> {
        let mode = if executable { "0o700" } else { "0o600" };
        let script = format!(
            "import os, sys
target = sys.argv[1]
os.makedirs(os.path.dirname(target), exist_ok=True)
with open(target, 'wb') as f: f.write(sys.stdin.buffer.read())
os.chmod(target, {mode})"
        );
        let options = json!({
            "Cmd": ["python3", "-c", script, target],
            "AttachStdin": true,
            "AttachStdout": true,
            "AttachStderr": true,
            "WorkingDir": HOME,
            "Env": ["HOME=/home/rakazo"],
        });
        let exec = self.docker.create_exec(id, &options).await?;
        let mut attached = self.docker.start_exec(&exec, true).await?;
        let feeding = attached.feed(content, true);
        let mut output = BytesMut::new();
        let read = async {
            while let Some(piece) = attached.next().await? {
                // Only what goes wrong is printed; keep enough of it to tell.
                if output.len() < 64 * 1024 {
                    output.extend_from_slice(&piece);
                }
            }
            Ok::<_, Failure>(())
        };
        tokio::select! {
            read = read => read?,
            () = feeding => {}
        }
        if self.docker.exec_status(&exec).await? == 0 {
            return Ok(());
        }
        let (stdout, stderr) = demux(output.freeze());
        let said = [stderr, stdout].into_iter().find(|said| !said.is_empty());
        Err(Failure::new(
            said.unwrap_or_else(|| "file write failed".into()),
        ))
    }
}

fn timeout_note(open_line: bool, timeout_ms: u64) -> String {
    let separator = if open_line { "\n" } else { "" };
    format!("{separator}command timed out after {timeout_ms} ms\n")
}
