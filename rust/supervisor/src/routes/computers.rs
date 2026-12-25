//! Making, stopping and deleting computers, and running commands in them.

use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::unfold;
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderValue, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use rakazo_core::body::{Body, BoxError};
use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::{Call, Handled, Stop, failed, note, ok, refuse};
use crate::app::App;
use crate::browser::Request;
use crate::check::{Checked, Invalid, Object, require};
use crate::computer::{HOME, is_running, text};
use crate::create::{Asked, Started};
use crate::desktop;
use crate::docker::{Chunk, Source};
use crate::exec::{Command, Event, Output, command_env};
use crate::screens::{IDENTITY, Screen};
use crate::settings::ScreenNetwork;

const KEEP_ALIVE: Duration = Duration::from_secs(15);
const KILL_LOOKS: u32 = 30;
const KILL_LOOK_EVERY: Duration = Duration::from_secs(1);
const BROWSER_TIMEOUT_MS: u64 = 25_000;
const MAX_BROWSER_ANSWER_BYTES: usize = 512 * 1024;
const BROWSER_LOST: &str = "Page browser unavailable or interrupted";

struct Shell {
    argv: Vec<String>,
    cwd: Option<String>,
    env: Vec<String>,
    timeout_ms: Option<i64>,
}

impl Shell {
    fn parse(body: &Value) -> Checked<Self> {
        let body = Object::of(body)?;
        let text = |value: &Value| value.as_str().map(str::to_owned).ok_or(Invalid);
        let argv = body.list("argv", usize::MAX)?;
        let env = match body.maybe("env") {
            None => Vec::new(),
            Some(env) => {
                let env = env.as_object().ok_or(Invalid)?.iter();
                env.map(|(name, value)| Ok(format!("{name}={}", text(value)?)))
                    .collect::<Checked<_>>()?
            }
        };
        let timeout_ms = body.maybe_integer("timeoutMs")?;
        require(timeout_ms.is_none_or(|timeout| timeout > 0))?;
        Ok(Self {
            argv: argv.iter().map(text).collect::<Checked<_>>()?,
            cwd: body.maybe_text("cwd")?.map(str::to_owned),
            env,
            timeout_ms,
        })
    }
}

fn line(event: Event) -> Bytes {
    let event = match event {
        Event::Exit(code) => json!({ "type": "exit", "code": code }),
        Event::Output(Chunk { source, text }) => {
            let source = match source {
                Source::Stdout => "stdout",
                Source::Stderr => "stderr",
            };
            json!({ "type": source, "data": text })
        }
    };
    format!("{event}\n").into()
}

/// A line per event. While nothing happens, and nothing waits to be read, blank lines keep the
/// connection open; readers skip them.
fn event_lines(events: mpsc::Receiver<Event>) -> Body {
    let mut quiet = interval_at(Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
    quiet.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let lines = unfold((events, quiet), async |(mut events, mut quiet)| {
        let line = tokio::select! {
            biased;
            event = events.recv() => line(event?),
            _ = quiet.tick() => Bytes::from_static(b"\n"),
        };
        Some((Ok::<_, BoxError>(Frame::data(line)), (events, quiet)))
    });
    BodyExt::boxed_unsync(StreamBody::new(lines))
}

/// Whether the page helper found no browser, before it did anything.
fn found_no_browser(output: &Output) -> bool {
    let reply = parse_json(&output.stdout).ok().filter(|_| output.code == 0);
    reply.is_some_and(|reply: Value| {
        reply.get("ok") == Some(&Value::Bool(false))
            && reply.get("uncertain") != Some(&Value::Bool(true))
            && text(&reply, "/error").is_some_and(|error| error.starts_with("CDP not ready"))
    })
}

/// The page helper's own reply when it refused a command.
fn refusal(stdout: &str) -> Option<Value> {
    let reply: Value = parse_json(stdout).ok()?;
    let refused = reply.get("ok") == Some(&Value::Bool(false)) && text(&reply, "/error").is_some();
    refused.then_some(reply)
}

impl App {
    /// Stops a container, killing one too starved to exit when asked.
    async fn stop_or_kill(&self, id: &str) -> Result<(), Failure> {
        let Err(error) = self.docker.stop(id, None).await else {
            return Ok(());
        };
        let _ = self.docker.kill(id).await;
        for _ in 0..KILL_LOOKS {
            if !is_running(&self.docker.container(id).await?) {
                return Ok(());
            }
            tokio::time::sleep(KILL_LOOK_EVERY).await;
        }
        Err(error)
    }
}

impl Call {
    pub(super) async fn create(mut self) -> Handled {
        let body = self.json()?;
        let asked = Asked::parse(&body)?;
        let who = self.who();
        let own = who.bot.as_ref() == Some(&asked.bot) && who.space.as_ref() == Some(&asked.space);
        let started = if own {
            self.app.start_computer(&asked).await
        } else {
            Err(Failure::new("computer identity mismatch"))
        };
        let image = &self.app.settings.image;
        Ok(match started {
            Ok(Started::Resumed { id, started }) => ok(&json!({
                "id": id, "image": image, "resumed": true, "started": started,
            })),
            Ok(Started::Created { id }) => ok(&json!({
                "id": id, "image": image, "resumed": false,
            })),
            Ok(Started::Refused { limit }) => refuse(
                StatusCode::TOO_MANY_REQUESTS,
                &format!("Computer limit reached for space (max: {limit})"),
            ),
            Err(error) => failed(StatusCode::INTERNAL_SERVER_ERROR, &error),
        })
    }

    pub(super) async fn computer(self) -> Response<Body> {
        match self.app.computer(&self.id, &self.who()).await {
            Ok(info) => ok(&json!({
                "id": self.id,
                "running": is_running(&info),
                "image": info.pointer("/Config/Image"),
            })),
            Err(error) => failed(StatusCode::NOT_FOUND, &error),
        }
    }

    pub(super) async fn exec(mut self) -> Handled {
        let body = self.json()?;
        let shell = Shell::parse(&body)?;
        drop(body);
        let who = self.who();
        match self.app.computer(&self.id, &who).await {
            // Told now: inside the stream the caller could not start the computer and try again.
            Ok(info) if !is_running(&info) => {
                return Ok(refuse(StatusCode::CONFLICT, "computer is not running"));
            }
            Ok(_) => {}
            Err(error) => {
                note(&error);
                let told = json!({ "stdout": "", "stderr": error.message, "code": 1 });
                return Ok(ok(&told));
            }
        }
        // Only the bot's own screen: without one, a graphical command fails instead of using
        // another bot's.
        let layout = self.app.screens.layout(&self.id, &who.screen_key(&self.id));
        let mut env = command_env(layout);
        env.extend(shell.env);
        let command = Command {
            argv: match shell.argv.is_empty() {
                true => vec!["/bin/echo".into(), "ready".into()],
                false => shell.argv,
            },
            env,
            cwd: shell.cwd.unwrap_or_else(|| HOME.into()),
            timeout_ms: Some(self.app.settings.command_timeout(shell.timeout_ms)),
            stdin: None,
            gone: None,
        };
        // One waiting event at most, so a slow reader slows the command and not memory.
        let (sender, events) = mpsc::channel(1);
        let (app, id) = (self.app, self.id);
        App::spawn(async move {
            if let Err(error) = app.stream(&id, command, &sender).await {
                let chunk = Chunk {
                    source: Source::Stderr,
                    text: error.message,
                };
                let _ = sender.send(Event::Output(chunk)).await;
                let _ = sender.send(Event::Exit(1)).await;
            }
        });
        let mut response = Response::new(event_lines(events));
        for (name, value) in [
            (CONTENT_TYPE.as_str(), "application/x-ndjson; charset=utf-8"),
            (CACHE_CONTROL.as_str(), "no-cache, no-transform"),
            ("x-accel-buffering", "no"),
        ] {
            let value = HeaderValue::from_static(value);
            response.headers_mut().insert(name, value);
        }
        Ok(response)
    }

    async fn run_browser(&self, request: &Request, screen: &Screen) -> Result<Output, Failure> {
        let body = request.body.to_string();
        let mut argv = vec![
            "/usr/local/bin/rakazo-page-browser".to_owned(),
            request.command.to_owned(),
        ];
        // Older images read their arguments only here.
        if !request.carries_secret {
            argv.push(body.clone());
        }
        let mut env = vec![
            format!("DISPLAY={}", screen.layout.display()),
            format!("RAKAZO_CDP_PORT={}", screen.layout.debug_port()),
        ];
        if request.command == "hydrate_session" {
            env.push(format!("RAKAZO_BROWSER_PROFILE={}", screen.profile));
        }
        env.extend(
            [
                "HOME=/home/rakazo",
                "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                "RAKAZO_BROWSER_WATCH_STDIN=1",
                "RAKAZO_BROWSER_ARGS_STDIN=1",
            ]
            .map(str::to_owned),
        );
        if let Some(limit) = &self.app.settings.browser_upload_max_bytes {
            env.push(format!("RAKAZO_BROWSER_UPLOAD_MAX_BYTES={limit}"));
        }
        self.run(Command {
            argv,
            env,
            cwd: HOME.into(),
            timeout_ms: Some(BROWSER_TIMEOUT_MS),
            stdin: Some(format!("{body}\n").into()),
            gone: Some(self.gone.clone()),
        })
        .await
    }

    async fn ask_browser(&self, request: &Request) -> Result<Value, Failure> {
        let who = self.who();
        let screen = self.app.screen(&self.id, &who, true, true).await?;
        let mut output = self.run_browser(request, &screen).await?;
        // Without its setup, a browser that exited since is started before one more try. A purchase
        // check never starts it: without a browser there is nothing to buy.
        if screen.reused && request.command != "purchase_check" && found_no_browser(&output) {
            let screen = self.app.screen(&self.id, &who, true, false).await?;
            output = self.run_browser(request, &screen).await?;
        }
        let fits = output.stdout.len() <= MAX_BROWSER_ANSWER_BYTES;
        // Exit code 2 refuses a command before touching the page, as an older image does with one
        // it does not know. The caller can tell that from a check that failed.
        if output.code == 2
            && fits
            && let Some(refused) = refusal(&output.stdout)
        {
            return Ok(refused);
        }
        // Anything else that is not an answer does not say what was done to the page.
        if output.code != 0 || !fits {
            if !output.stderr.contains("command timed out") {
                return Err(Failure::new(BROWSER_LOST));
            }
            let advice = if request.command == "act" {
                "Inspect the screen before continuing."
            } else {
                "Retry once before using other tools."
            };
            return Err(Failure::new(format!(
                "Page browser timed out; the page may be busy or blocked by a dialog. {advice}"
            )));
        }
        crate::computer::create::printed(&output.stdout)
    }

    pub(super) async fn browser(mut self) -> Handled {
        let body = self.json()?;
        // Refused before anything reaches the computer: this code alone tells the caller that
        // nothing ran, so it can keep a one-time code for another try.
        let Ok(request) = Request::parse(&body) else {
            return Err(Stop::Answer(super::json(
                StatusCode::BAD_REQUEST,
                &json!({
                    "ok": false,
                    "code": "invalid_browser_request",
                    "error": "Invalid page browser request",
                }),
            )));
        };
        drop(body);
        let error = match self.ask_browser(&request).await {
            Ok(reply) => return Ok(ok(&reply)),
            Err(error) => error,
        };
        note(&error);
        let told = match error.message.as_str() {
            "" | BROWSER_LOST => {
                format!("{BROWSER_LOST}. Inspect the screen before continuing.")
            }
            told => told.to_owned(),
        };
        Ok(ok(&json!({
            "ok": false,
            "fallback": "computer_act",
            "uncertain": request.command == "act",
            "error": told,
        })))
    }

    /// Lets every browser save its profile, then stops the computer.
    async fn stop_gently(&self) -> Result<(), Failure> {
        let id = &self.id;
        let work = async {
            let info = self.app.docker.container(id).await?;
            let mut saved = Ok(());
            if is_running(&info) {
                let command = Command::bash(desktop::quiesce_browsers());
                let quiet = self.run(command).await;
                saved = quiet
                    .and_then(|quiet| quiet.succeeded("bot browsers failed to stop"))
                    .map(drop);
                self.app.stop_or_kill(id).await?;
            }
            self.app.screens.clear(id);
            saved
        };
        self.app.with_screens(id, work).await
    }

    async fn try_stop(&self, bot: Option<&str>, discard: bool) -> Result<bool, Failure> {
        let (app, id) = (&self.app, &self.id);
        if discard && self.gone.is_cancelled() {
            return Ok(false);
        }
        let info = app.computer(id, &self.who()).await?;
        if discard {
            // A stuck screen command can hold the computer's screens until it exits.
            if is_running(&info) {
                app.stop_or_kill(id).await?;
            }
            app.screens.clear(id);
        } else {
            self.stop_gently().await?;
        }
        if let Some(bot) = bot.filter(|_| app.screen_network() != ScreenNetwork::Internal) {
            let _turn = match discard {
                true => None,
                false => Some(app.bots.lock(bot).await),
            };
            if let Err(error) = app.reclaim_network(id, bot).await {
                let message = "computer network reclaim failed";
                app.log.error(message, &error, &[]);
            }
        }
        Ok(true)
    }

    pub(super) async fn stop(self) -> Response<Body> {
        let discard = self.is_set("x-rakazo-discard-unsaved");
        let who = self.who();
        // The API can give up before Docker is done. The next start waits for a late kill.
        let _turn = match who.bot().filter(|_| discard) {
            Some(bot) => Some(self.app.bots.lock(bot).await),
            None => None,
        };
        match self.try_stop(who.bot(), discard).await {
            Ok(true) => ok(&json!({ "ok": true })),
            Ok(false) => refuse(StatusCode::CONFLICT, "stop cancelled"),
            Err(error) => gone_or(&error, "computer failed to stop"),
        }
    }

    pub(super) async fn delete(self) -> Response<Body> {
        let who = self.who();
        let (app, id) = (&self.app, &self.id);
        let work = async {
            let Some(bot) = who.bot() else {
                return Err(Failure::new("missing computer identity"));
            };
            let _turn = app.bots.lock(bot).await;
            app.computer(id, &who).await?;
            match app.docker.remove(id, true).await {
                // Any other failure can leave the computer running.
                Err(error) if error.status != Some(404) => return Err(error),
                _ => {}
            }
            app.forget_screens(id);
            if app.screen_network() != ScreenNetwork::Internal {
                app.remove_networks(bot).await;
            }
            Ok(())
        };
        match work.await {
            Ok(()) => ok(&json!({ "ok": true })),
            Err(error) => gone_or(&error, "computer failed to delete"),
        }
    }
}

/// Tells that a computer is not the caller's or is gone, or else only that this failed.
fn gone_or(error: &Failure, otherwise: &str) -> Response<Body> {
    if error.is(IDENTITY) {
        return refuse(StatusCode::FORBIDDEN, "invalid computer identity");
    }
    if error.status == Some(404) {
        return refuse(StatusCode::NOT_FOUND, "computer not found");
    }
    note(error);
    refuse(StatusCode::INTERNAL_SERVER_ERROR, otherwise)
}
