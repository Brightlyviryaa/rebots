//! Seeing and working a computer's screen.

use std::time::Duration;

use http::{Response, StatusCode};
use rakazo_core::body::Body;
use rakazo_core::failure::Failure;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Call, Handled, failed, note, ok, redirect, refuse};
use crate::actions::{Action, Input, MAX_ACTIONS, control_handles, in_home, relative};
use crate::check::{Checked, Object, require, token};
use crate::control::{Attempt, Endpoint};
use crate::desktop;
use crate::exec::{Command, command_env};
use crate::screens::IDENTITY;

const CONTROL_RELEASED: i64 = 75;

struct Batch {
    actions: Vec<Action>,
    observe: bool,
    settle_ms: f64,
}

impl Batch {
    fn parse(body: &Value) -> Checked<Self> {
        let body = Object::of(body)?;
        let actions = body.list("actions", MAX_ACTIONS)?.iter();
        let settle_ms = body.maybe_number("settleMs")?.unwrap_or(0.0);
        require((0.0..=5_000.0).contains(&settle_ms))?;
        Ok(Self {
            actions: actions.map(Action::parse).collect::<Checked<_>>()?,
            observe: body.maybe_flag("observe")?.unwrap_or(true),
            settle_ms,
        })
    }
}

struct Mode {
    /// Who controls the screen from now on, or watches it when nobody does.
    interactive: bool,
    token: Option<String>,
    revoke: bool,
}

impl Mode {
    fn parse(body: &Value) -> Checked<Self> {
        let body = Object::of(body)?;
        let interactive = body.maybe_flag("interactive")?;
        let given = body.maybe_text("controlToken")?.map(token).transpose()?;
        let mode = Self {
            interactive: interactive.ok_or(crate::check::Invalid)?,
            token: given.map(str::to_owned),
            revoke: body.maybe_flag("revokeControl")?.unwrap_or(true),
        };
        require(!mode.interactive || mode.token.is_some())?;
        Ok(mode)
    }
}

struct Terminal {
    control_token: String,
    cwd: String,
}

impl Terminal {
    fn parse(body: &Value) -> Checked<Self> {
        let body = Object::of(body)?;
        Ok(Self {
            control_token: token(body.text("controlToken")?)?.to_owned(),
            cwd: body
                .maybe_sized("cwd", 0, 4096)?
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

impl Call {
    fn control(&self, info: &Value) -> Option<Endpoint> {
        Endpoint::of(info, self.app.settings.control_via_loopback)
    }

    async fn try_observe(&self) -> Result<Value, Failure> {
        let screen = self.app.screen(&self.id, &self.who(), true, false).await?;
        if let Some(control) = self.control(&screen.info) {
            let seen = control.run(&[], screen.layout, &screen.profile, true, 0.0);
            // Looking changes nothing, so any failure is followed by the slower way.
            if let Attempt::Done(done) = seen.await
                && let Some(seen) = done.observation
            {
                return Ok(seen);
            }
        }
        self.app.observe(&self.id, screen.layout).await
    }

    pub(super) async fn observe(self) -> Response<Body> {
        match self.try_observe().await {
            Ok(seen) => ok(&seen),
            Err(error) => failed(StatusCode::INTERNAL_SERVER_ERROR, &error),
        }
    }

    async fn try_actions(&self, batch: &Batch) -> Result<Value, Failure> {
        let Batch {
            actions,
            observe,
            settle_ms,
        } = batch;
        let screen = self.app.screen(&self.id, &self.who(), true, false).await?;
        let control = self
            .control(&screen.info)
            .filter(|_| control_handles(&screen.info, actions));
        let attempt = match control {
            Some(control) => {
                let run = control.run(
                    actions,
                    screen.layout,
                    &screen.profile,
                    *observe,
                    *settle_ms,
                );
                run.await
            }
            None => Attempt::Unavailable,
        };
        let (completed, seen) = match attempt {
            Attempt::Done(done) => (done.completed, done.observation),
            Attempt::Failed(error) => return Err(error),
            Attempt::Unavailable => {
                if !actions.is_empty() {
                    let apply = self
                        .app
                        .apply(&self.id, actions, screen.layout, &screen.profile);
                    apply.await?;
                }
                tokio::time::sleep(Duration::from_secs_f64(settle_ms / 1_000.0)).await;
                (actions.len().into(), None)
            }
        };
        if !observe {
            return Ok(json!({ "completed": completed }));
        }
        let seen = match seen {
            Some(seen) => seen,
            None => self.app.observe(&self.id, screen.layout).await?,
        };
        Ok(json!({ "completed": completed, "observation": seen }))
    }

    pub(super) async fn actions(mut self) -> Handled {
        let batch = Batch::parse(&self.json()?)?;
        Ok(match self.try_actions(&batch).await {
            Ok(done) => ok(&done),
            Err(error) => failed(StatusCode::INTERNAL_SERVER_ERROR, &error),
        })
    }

    async fn try_screen(&self) -> Result<String, Failure> {
        let (app, id) = (&self.app, &self.id);
        let screen = app.screen(id, &self.who(), false, false).await?;
        app.screen_url(id, &screen.info, &screen.view_token).await
    }

    pub(super) async fn screen(self) -> Response<Body> {
        match self.try_screen().await {
            Ok(url) => redirect(&url),
            Err(error) => {
                note(&error);
                refuse(StatusCode::NOT_FOUND, "computer not found")
            }
        }
    }

    async fn try_screen_mode(&self, mode: &Mode) -> Result<String, Failure> {
        let (app, id, who) = (&self.app, &self.id, self.who());
        let info = app.computer(id, &who).await?;
        let controller = mode.token.as_deref().filter(|_| mode.interactive);
        let keeps = !mode.interactive && !mode.revoke;
        let work = async {
            let screen = app.ensure_screen(id, &who, keeps).await?;
            let changed = match controller {
                Some(token) => {
                    app.start_control(id, screen.layout, token).await?;
                    true
                }
                None if mode.revoke => {
                    let token = mode.token.as_deref();
                    app.end_control(id, screen.layout, token).await?
                }
                None => false,
            };
            if changed {
                app.screens.control_changed(id, &screen.key, controller);
            }
            Ok::<_, Failure>(screen.view_token)
        };
        let view_token = app.with_screens(id, work).await?;
        let token = controller.unwrap_or(&view_token);
        app.screen_url(id, &info, token).await
    }

    pub(super) async fn screen_mode(mut self) -> Handled {
        let mode = Mode::parse(&self.json()?)?;
        Ok(match self.try_screen_mode(&mode).await {
            Ok(url) => ok(&json!({ "screenUrl": url })),
            Err(error) => failed(StatusCode::BAD_REQUEST, &error),
        })
    }

    /// The terminal's address, or nothing when the caller no longer controls the screen.
    async fn try_terminal(&self, asked: &Terminal) -> Result<Option<String>, Failure> {
        let (app, id, who) = (&self.app, &self.id, self.who());
        let info = app.computer(id, &who).await?;
        let cwd = in_home(&relative(&asked.cwd)?);
        let own = Uuid::new_v4().to_string();
        let work = async {
            let screen = app.ensure_screen(id, &who, false).await?;
            let script = desktop::terminal(screen.layout, &asked.control_token, &own, &cwd);
            let command = Command::bash(script).env(command_env(Some(screen.layout)));
            let done = app.run(id, command).await?;
            if done.code == CONTROL_RELEASED {
                return Ok(false);
            }
            done.succeeded("terminal failed to start").map(|_| true)
        };
        if !app.with_screens(id, work).await? {
            return Ok(None);
        }
        app.screen_url(id, &info, &own).await.map(Some)
    }

    pub(super) async fn terminal(mut self) -> Handled {
        let asked = Terminal::parse(&self.json()?)?;
        Ok(match self.try_terminal(&asked).await {
            Ok(Some(url)) => ok(&json!({ "terminalUrl": url })),
            Ok(None) => refuse(StatusCode::CONFLICT, "screen control is not active"),
            Err(error) => failed(StatusCode::BAD_REQUEST, &error),
        })
    }

    async fn try_input(&self, input: &Input) -> Result<bool, Failure> {
        let screen = self.app.screen(&self.id, &self.who(), true, false).await?;
        let mut argv = vec![
            "env".to_owned(),
            format!("DISPLAY={}", screen.layout.display()),
        ];
        argv.extend(input.command());
        Ok(self.run(Command::new(argv)).await?.code == 0)
    }

    pub(super) async fn input(mut self) -> Handled {
        let body = self.json()?;
        let fields = Object::of(&body)?;
        let input = Input::parse(fields.need("input")?)?;
        let lease = fields.maybe_text("leaseId")?;
        let refused = |error: &str| {
            let told = json!({ "ok": false, "error": error });
            super::json(StatusCode::INTERNAL_SERVER_ERROR, &told)
        };
        Ok(match self.try_input(&input).await {
            Ok(true) => ok(&json!({ "ok": true, "leaseId": lease })),
            Ok(false) => refused("input failed"),
            Err(error) => {
                note(&error);
                refused(&error.message)
            }
        })
    }

    pub(super) async fn release_screen(self) -> Response<Body> {
        let who = self.who();
        let (app, id) = (&self.app, &self.id);
        if let Err(error) = app.computer(id, &who).await {
            // Only here does a 404 mean the computer; later it can be a command that ended.
            if error.is(IDENTITY) {
                return refuse(StatusCode::FORBIDDEN, "invalid computer identity");
            }
            if error.status == Some(404) {
                return refuse(StatusCode::NOT_FOUND, "computer not found");
            }
            return failed(StatusCode::INTERNAL_SERVER_ERROR, &error);
        }
        let cancel = self.is_set("x-rakazo-cancel-run-work");
        let warm = self.is_set("x-rakazo-preserve-screen") && !cancel;
        let release = app.release_screen(id, &who, warm, cancel);
        match app.with_screens(id, release).await {
            Ok(()) => ok(&json!({ "ok": true })),
            Err(error) => failed(StatusCode::INTERNAL_SERVER_ERROR, &error),
        }
    }
}
