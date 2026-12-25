//! The screens of each computer: which one a bot or run has, setting it up, and closing it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::body::OwnedTask;
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::locks::{KeyedLocks, hold};
use serde_json::Value;
use tokio::time::Instant;
use uuid::Uuid;

use crate::app::App;
use crate::computer::{belongs_to, is_running, started_at};
use crate::desktop::{self, Layout};
use crate::exec::{Command, Output};
use crate::lease;

/// How long a page browser request trusts the last setup instead of repeating it.
const REUSE: Duration = Duration::from_secs(30);
/// How long a screen stays open with no run on it and nobody controlling it.
const IDLE: Duration = Duration::from_secs(30 * 60);
const IDLE_CLOSE_MS: u64 = 15_000;
pub const IDENTITY: &str = "ComputerIdentityError";

/// Who a request acts for, as the API sends it.
#[derive(Clone, Default)]
pub struct Identity {
    pub bot: Option<String>,
    pub space: Option<String>,
    pub screen: Option<String>,
    pub lease: Option<String>,
}

fn given(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|value| !value.is_empty())
}

impl Identity {
    pub fn bot(&self) -> Option<&str> {
        given(self.bot.as_ref())
    }

    pub fn space(&self) -> Option<&str> {
        given(self.space.as_ref())
    }

    fn lease(&self) -> Option<&str> {
        given(self.lease.as_ref())
    }

    /// The name of its screen in a computer.
    pub fn screen_key(&self, computer: &str) -> String {
        let named = given(self.screen.as_ref()).or(self.bot());
        named.unwrap_or(computer).to_owned()
    }
}

struct Slot {
    /// Tells this slot from a later one under the same name.
    serial: u64,
    index: u32,
    lease: Option<String>,
    releasing: bool,
    view_token: Option<String>,
    idle_at: Option<Instant>,
    controlled: bool,
    control_token: Option<String>,
    /// When the setup last finished on the current boot.
    ensured_at: Option<Instant>,
}

impl Slot {
    /// Since when no run is on it and nobody controls it.
    fn idle_since(&self) -> Option<Instant> {
        self.idle_at.filter(|_| !self.releasing && !self.controlled)
    }

    fn recently_ensured(&self) -> bool {
        let recent = self.ensured_at.is_some_and(|at| at.elapsed() < REUSE);
        recent && !self.releasing && !self.controlled && self.control_token.is_none()
    }

    fn refuse_older(&self, lease: Option<&str>) -> Result<(), Failure> {
        if lease.is_none_or(|lease| lease::can_take(self.lease.as_deref(), lease)) {
            return Ok(());
        }
        Err(Failure::new(
            "This Team Computer screen is owned by a newer execution.",
        ))
    }
}

/// The screens of one computer since one of its boots.
#[derive(Clone, Default)]
struct Slots(Arc<Mutex<HashMap<String, Slot>>>);

fn next_serial() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

impl Slots {
    fn with<T>(&self, key: &str, work: impl FnOnce(&mut Slot) -> T) -> Option<T> {
        hold(&self.0).get_mut(key).map(work)
    }

    fn is_empty(&self) -> bool {
        hold(&self.0).is_empty()
    }

    /// The slot of a screen, given one when it has none.
    fn claim(&self, key: &str, asked: Option<&String>, limit: u32) -> Result<u32, Failure> {
        let mut slots = hold(&self.0);
        let lease = given(asked);
        if let Some(slot) = slots.get_mut(key) {
            if slot.releasing {
                return Err(Failure::new(
                    "This Team Computer screen is still being released.",
                ));
            }
            slot.refuse_older(lease)?;
            if lease.is_some() && slot.lease.as_deref() != lease {
                slot.lease = asked.cloned();
                slot.idle_at = None;
            }
            return Ok(slot.index);
        }
        let used: HashSet<u32> = slots.values().map(|slot| slot.index).collect();
        let index = (0..limit)
            .find(|index| !used.contains(index))
            .ok_or_else(|| {
                Failure::new(format!(
                    "This Team Computer cannot allocate another screen (limit {limit})."
                ))
            })?;
        let slot = Slot {
            serial: next_serial(),
            index,
            lease: asked.cloned(),
            releasing: false,
            view_token: None,
            idle_at: asked.is_none().then(Instant::now),
            controlled: false,
            control_token: None,
            ensured_at: None,
        };
        slots.insert(key.to_owned(), slot);
        Ok(index)
    }

    /// Marks a screen as being released, unless a newer execution holds it.
    fn release(&self, key: &str, lease: Option<&str>) -> Option<u32> {
        self.with(key, |slot| {
            let held = slot.lease.as_deref();
            if lease.is_some_and(|lease| !lease::can_release(held, lease)) {
                return None;
            }
            if !slot.releasing {
                slot.releasing = true;
                // A release stops the screen's viewer, so the next request sets it up again.
                slot.ensured_at = None;
            }
            Some(slot.index)
        })?
    }

    fn forget(&self, key: &str, index: u32) {
        let mut slots = hold(&self.0);
        let released = |slot: &Slot| slot.releasing && slot.index == index;
        if slots.get(key).is_some_and(released) {
            slots.remove(key);
        }
    }

    /// Ends a release that leaves the screen open for its next run.
    fn keep_warm(&self, key: &str, index: u32) {
        self.with(key, |slot| {
            if slot.releasing && slot.index == index {
                slot.releasing = false;
                slot.controlled = false;
                slot.control_token = None;
                slot.idle_at = Some(Instant::now());
            }
        });
    }

    /// The screen idle the longest, when every index below `limit` is taken.
    fn oldest_idle(&self, limit: u32) -> Option<(String, Option<String>)> {
        let slots = hold(&self.0);
        let used: HashSet<u32> = slots.values().map(|slot| slot.index).collect();
        if (0..limit).any(|index| !used.contains(&index)) {
            return None;
        }
        let idle = slots.iter().filter(|(_, slot)| slot.index < limit);
        let idle = idle.filter_map(|(key, slot)| Some((slot.idle_since()?, slot.index, key, slot)));
        let (.., key, slot) = idle.min_by_key(|(since, index, ..)| (*since, *index))?;
        Some((key.clone(), slot.lease.clone()))
    }
}

struct Computer {
    /// When the container started that these screens run in.
    boot: Option<String>,
    slots: Slots,
}

struct Timer {
    serial: u64,
    since: Instant,
    _sleeping: OwnedTask,
}

#[derive(Default)]
pub struct Screens {
    computers: Mutex<HashMap<String, Computer>>,
    /// Claims, releases and closes in one computer take turns, so a late release cannot end the
    /// browser of a screen claimed again since.
    locks: KeyedLocks,
    timers: Mutex<HashMap<String, HashMap<String, Timer>>>,
}

impl Screens {
    fn slots(&self, id: &str) -> Option<Slots> {
        let computers = hold(&self.computers);
        computers.get(id).map(|computer| computer.slots.clone())
    }

    /// The screens of a computer that started at `started`. Its processes do not survive a restart,
    /// so screens of an earlier boot are forgotten.
    fn current(&self, id: &str, started: Option<&str>) -> Option<Slots> {
        let mut computers = hold(&self.computers);
        let computer = computers.get(id)?;
        let boots = computer.boot.as_deref().zip(started);
        if boots.is_some_and(|(recorded, started)| recorded != started) {
            computers.remove(id);
            return None;
        }
        Some(computer.slots.clone())
    }

    fn is_on_boot(&self, id: &str, started: &str) -> bool {
        let computers = hold(&self.computers);
        let boot = computers.get(id).and_then(|found| found.boot.as_deref());
        boot == Some(started)
    }

    pub fn clear(&self, id: &str) {
        hold(&self.computers).remove(id);
    }

    /// The screen a bot or run has now, without giving it one.
    pub fn layout(&self, id: &str, key: &str) -> Option<Layout> {
        let index = self.slots(id)?.with(key, |slot| slot.index)?;
        Some(Layout { index })
    }

    /// Notes who controls a screen after its control changed.
    pub fn control_changed(&self, id: &str, key: &str, token: Option<&str>) {
        let Some(slots) = self.slots(id) else {
            return;
        };
        slots.with(key, |slot| {
            slot.controlled = token.is_some();
            slot.control_token = token.map(str::to_owned);
            if token.is_none() && slot.idle_at.is_some() {
                slot.idle_at = Some(Instant::now());
            }
        });
    }
}

/// A screen ready for use.
#[derive(Clone)]
pub struct Screen {
    pub info: Arc<Value>,
    pub layout: Layout,
    pub key: String,
    pub profile: String,
    pub view_token: String,
    /// Whether its setup was skipped because it ran moments ago.
    pub reused: bool,
}

impl App {
    /// The inspected container, when it is this bot's computer.
    pub async fn computer(&self, id: &str, who: &Identity) -> Result<Arc<Value>, Failure> {
        let (Some(bot), Some(space)) = (who.bot(), who.space()) else {
            return Err(Failure::named(IDENTITY, "missing computer identity"));
        };
        let info = self.docker.container(id).await?;
        if belongs_to(&info, bot, space, &self.settings.image) {
            Ok(Arc::new(info))
        } else {
            Err(Failure::named(IDENTITY, "computer identity mismatch"))
        }
    }

    /// Runs `work` while nothing else changes the computer's screens, then sets one timer for each
    /// screen left idle.
    pub async fn with_screens<T>(self: &Arc<Self>, id: &str, work: impl Future<Output = T>) -> T {
        let _turn = self.screens.locks.lock(id).await;
        let done = work.await;
        self.arm_timers(id);
        done
    }

    /// Forgets a removed computer's screens. Its removal ends stuck screen commands, so this never
    /// waits for them; one still running can record its screens on the way out, so this runs again
    /// after it.
    pub fn forget_screens(self: &Arc<Self>, id: &str) {
        self.screens.clear(id);
        self.arm_timers(id);
        let (app, id) = (self.clone(), id.to_owned());
        Self::spawn(async move {
            app.screens.locks.settled(&id).await;
            app.screens.clear(&id);
            app.arm_timers(&id);
        });
    }

    fn arm_timers(self: &Arc<Self>, id: &str) {
        let mut idle: HashMap<String, (u64, Instant)> = HashMap::new();
        if let Some(slots) = self.screens.slots(id) {
            for (key, slot) in hold(&slots.0).iter() {
                if let Some(since) = slot.idle_since() {
                    idle.insert(key.clone(), (slot.serial, since));
                }
            }
        }
        let mut all = hold(&self.screens.timers);
        let timers = all.entry(id.to_owned()).or_default();
        timers.retain(|key, timer| idle.get(key) == Some(&(timer.serial, timer.since)));
        for (key, (serial, since)) in idle {
            timers.entry(key.clone()).or_insert_with(|| {
                let (app, id) = (self.clone(), id.to_owned());
                let sleeping = OwnedTask::spawn(async move {
                    tokio::time::sleep_until(since + IDLE).await;
                    // Closing removes this timer, which would end a close running in it.
                    Self::spawn(async move { app.close_idle(&id, &key, serial, since).await });
                });
                Timer {
                    serial,
                    since,
                    _sleeping: sleeping,
                }
            });
        }
        if timers.is_empty() {
            all.remove(id);
        }
    }

    async fn close_idle(self: &Arc<Self>, id: &str, key: &str, serial: u64, since: Instant) {
        self.with_screens(id, async {
            {
                let mut all = hold(&self.screens.timers);
                let Some(timers) = all.get_mut(id) else {
                    return;
                };
                let own = |timer: &Timer| timer.serial == serial && timer.since == since;
                if !timers.get(key).is_some_and(own) {
                    return;
                }
                timers.remove(key);
            }
            let is_same =
                |slot: &mut Slot| slot.serial == serial && slot.idle_since() == Some(since);
            let Some(slots) = self.screens.slots(id) else {
                return;
            };
            if slots.with(key, is_same) != Some(true) {
                return;
            }
            let limit = Duration::from_millis(IDLE_CLOSE_MS);
            let info = match tokio::time::timeout(limit, self.docker.container(id)).await {
                Ok(Ok(info)) => Some(info),
                Ok(Err(error)) if error.status == Some(404) => None,
                failed => {
                    let error = match failed {
                        Ok(Err(error)) => error,
                        _ => Failure::new("The operation was aborted due to timeout"),
                    };
                    let message = "computer idle screen inspection failed";
                    self.log.error(message, &error, &[]);
                    slots.with(key, |slot| slot.idle_at = Some(Instant::now()));
                    return;
                }
            };
            // A stopped or removed computer has no screen processes left to stop.
            let Some(info) = info.filter(is_running) else {
                self.screens.clear(id);
                return;
            };
            let Some(slots) = self.screens.current(id, started_at(&info)) else {
                return;
            };
            if slots.with(key, |slot| slot.serial == serial) != Some(true) {
                return;
            }
            let Some(index) = slots.release(key, None) else {
                return;
            };
            let stop = Command::bash(desktop::stop_screen(Layout { index }, key));
            let stopped = self.run(id, stop.timeout_ms(IDLE_CLOSE_MS)).await;
            match stopped.and_then(stopped_screen) {
                Ok(()) => slots.forget(key, index),
                Err(error) => {
                    let message = "computer idle screen failed to close";
                    self.log.error(message, &error, &[]);
                    slots.keep_warm(key, index);
                }
            }
        })
        .await;
    }

    async fn stop_released(
        self: &Arc<Self>,
        id: &str,
        slots: &Slots,
        key: &str,
        index: u32,
    ) -> Result<(), Failure> {
        let stop = Command::bash(desktop::stop_screen(Layout { index }, key));
        stopped_screen(self.run(id, stop).await?)?;
        slots.forget(key, index);
        Ok(())
    }

    /// Makes a bot's or run's screen ready. `reuse` skips the setup of one set up moments ago.
    pub async fn screen(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        restore_control: bool,
        reuse: bool,
    ) -> Result<Screen, Failure> {
        self.computer(id, who).await?;
        self.with_screens(id, async {
            if reuse && let Some(recent) = self.recent_screen(id, who).await? {
                return Ok(recent);
            }
            self.ensure_screen(id, who, restore_control).await
        })
        .await
    }

    async fn recent_screen(&self, id: &str, who: &Identity) -> Result<Option<Screen>, Failure> {
        let info = Arc::new(self.docker.container(id).await?);
        let started = started_at(&info);
        let Some((slots, started)) = self.screens.current(id, started).zip(started) else {
            return Ok(None);
        };
        if !self.screens.is_on_boot(id, started) {
            return Ok(None);
        }
        let key = who.screen_key(id);
        let token = slots.with(&key, |slot| {
            let recent = slot.recently_ensured();
            slot.view_token.clone().filter(|_| recent)
        });
        let Some(Some(view_token)) = token else {
            return Ok(None);
        };
        // Still checks the lease: an older execution must not drive this screen.
        let index = slots.claim(&key, who.lease.as_ref(), self.settings.screen_limit)?;
        Ok(Some(Screen {
            info,
            layout: Layout { index },
            profile: desktop::browser_profile(&key),
            key,
            view_token,
            reused: true,
        }))
    }

    /// Sets up a screen; the caller holds the computer's screens.
    pub async fn ensure_screen(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        restore_control: bool,
    ) -> Result<Screen, Failure> {
        // Docker can restart the computer meanwhile.
        for _ in 0..3 {
            let screen = self.set_up_screen(id, who, restore_control).await?;
            let info = Arc::new(self.docker.container(id).await?);
            if started_at(&info) != started_at(&screen.info) {
                self.screens.clear(id);
                continue;
            }
            if let Some(computer) = hold(&self.screens.computers).get_mut(id) {
                if let Some(started) = started_at(&info) {
                    computer.boot = Some(started.to_owned());
                }
                let now = Some(Instant::now());
                computer
                    .slots
                    .with(&screen.key, |slot| slot.ensured_at = now);
            }
            if let Err(error) = self.rejoin_network(&info).await {
                let message = "computer network rejoin failed";
                self.log.error(message, &error, &[]);
            }
            return Ok(Screen { info, ..screen });
        }
        Err(Failure::new("computer restarted during screen setup"))
    }

    async fn set_up_screen(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        restore_control: bool,
    ) -> Result<Screen, Failure> {
        // Inspected under the lock: what was seen before waiting can describe an older boot.
        let info = Arc::new(self.docker.container(id).await?);
        let started = started_at(&info);
        let slots = match self.screens.current(id, started) {
            Some(slots) => slots,
            None => {
                let reset = self.run(id, Command::bash(desktop::reset())).await?;
                reset.succeeded("computer screens failed to reset")?;
                let computer = Computer {
                    // Noted now, so a failed setup does not lose which boot it was.
                    boot: started.map(str::to_owned),
                    slots: Slots::default(),
                };
                let slots = computer.slots.clone();
                hold(&self.screens.computers).insert(id.to_owned(), computer);
                slots
            }
        };
        let key = who.screen_key(id);
        let limit = self.settings.screen_limit;
        if slots.with(&key, |_| ()).is_none()
            && let Some((oldest, lease)) = slots.oldest_idle(limit)
            && let Some(index) = slots.release(&oldest, given(lease.as_ref()))
        {
            self.stop_released(id, &slots, &oldest, index).await?;
        }
        // An earlier release that could not stop the screen is finished first.
        let unfinished = slots.with(&key, |slot| match slot.releasing {
            true => slot.refuse_older(who.lease()).map(|()| Some(slot.index)),
            false => Ok(None),
        });
        if let Some(index) = unfinished.transpose()?.flatten() {
            self.stop_released(id, &slots, &key, index).await?;
        }
        let layout = Layout {
            index: slots.claim(&key, who.lease.as_ref(), limit)?,
        };
        let new_token = || Uuid::new_v4().to_string();
        let view_token = slots
            .with(&key, |slot| {
                slot.view_token.get_or_insert_with(new_token).clone()
            })
            .unwrap_or_else(new_token);
        let script = desktop::ensure_screen(layout, &key, &view_token);
        let ensured = self.run(id, Command::bash(script)).await?;
        if ensured.code != 0 {
            return Err(self
                .abandon_screen(id, &slots, &key, layout, &ensured)
                .await?);
        }
        let control = slots.with(&key, |slot| slot.control_token.clone());
        if let Some(token) = control.flatten().filter(|_| restore_control) {
            // The person in control gets the screen back after its viewer died.
            self.start_control(id, layout, &token).await?;
        }
        Ok(Screen {
            info,
            layout,
            profile: desktop::browser_profile(&key),
            key,
            view_token,
            reused: false,
        })
    }

    /// Stops a screen that did not start and says why it did not.
    async fn abandon_screen(
        self: &Arc<Self>,
        id: &str,
        slots: &Slots,
        key: &str,
        layout: Layout,
        ensured: &Output,
    ) -> Result<Failure, Failure> {
        let log = format!(
            "tail -c 4000 /tmp/rakazo/screen-{}-browser.log 2>/dev/null || true",
            layout.number()
        );
        let log = self.run(id, Command::bash(log)).await;
        let log = log.map(|log| log.stdout).unwrap_or_default();
        slots.release(key, None);
        self.stop_released(id, slots, key, layout.index).await?;
        if slots.is_empty() {
            self.screens.clear(id);
        }
        let said: Vec<&str> = [ensured.stderr.as_str(), &log]
            .into_iter()
            .filter(|said| !said.is_empty())
            .collect();
        let said = said.join("\n");
        Ok(match trim(&said) {
            "" => Failure::new(format!(
                "computer screen {} failed to start",
                layout.display()
            )),
            said => Failure::new(said),
        })
    }

    pub async fn start_control(
        self: &Arc<Self>,
        id: &str,
        layout: Layout,
        token: &str,
    ) -> Result<(), Failure> {
        let command = Command::bash(desktop::start_control(layout, token));
        let done = self.run(id, command).await?;
        done.succeeded("control screen failed to start").map(drop)
    }

    /// Ends control of a screen. False when someone else holds it by now.
    pub async fn end_control(
        self: &Arc<Self>,
        id: &str,
        layout: Layout,
        token: Option<&str>,
    ) -> Result<bool, Failure> {
        let command = Command::bash(desktop::end_control(layout, token));
        let done = self.run(id, command).await?;
        let done = done.succeeded("control screen failed to start")?;
        Ok(token.is_none() || done.stdout.contains("RAKAZO_CONTROL_RELEASED\n"))
    }

    /// Ends a run's use of its screen; the caller holds the computer's screens. `warm` keeps the
    /// screen as it is, `cancel` also ends its browser.
    pub async fn release_screen(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        warm: bool,
        cancel: bool,
    ) -> Result<(), Failure> {
        let info = self.docker.container(id).await?;
        let slots = self.screens.current(id, started_at(&info));
        let key = who.screen_key(id);
        let released = slots
            .as_ref()
            .and_then(|slots| Some((slots, slots.release(&key, who.lease())?)));
        let Some((slots, index)) = released else {
            // After a supervisor restart, a cancel still ends the browser this bot left behind.
            // With its screens known, a refused release means a newer execution has the screen.
            if slots.is_none() && cancel && !warm {
                let stop = Command::bash(desktop::stop_browser(&key));
                stopped_screen(self.run(id, stop).await?)?;
            }
            return Ok(());
        };
        let layout = Layout { index };
        if warm {
            let ended = self
                .run(id, Command::bash(desktop::end_control(layout, None)))
                .await;
            if ended.is_ok_and(|ended| ended.code == 0) {
                slots.keep_warm(&key, index);
                return Ok(());
            }
            // Someone might still control it, so it is stopped instead.
            return self.stop_released(id, slots, &key, index).await;
        }
        if cancel {
            return self.stop_released(id, slots, &key, index).await;
        }
        let stop = desktop::stop_transports(layout);
        stopped_screen(self.run(id, Command::bash(stop)).await?)?;
        // The display stays reserved for its browser, and the lease refuses delayed releases.
        slots.keep_warm(&key, index);
        slots.with(&key, |slot| slot.view_token = None);
        Ok(())
    }
}

fn stopped_screen(output: Output) -> Result<(), Failure> {
    output.succeeded("computer screen failed to stop").map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(name: &str) -> String {
        name.to_owned()
    }

    #[tokio::test(start_paused = true)]
    async fn hands_out_and_takes_back_screens() {
        let slots = Slots::default();
        assert_eq!(slots.claim("a", Some(&lease("r:1")), 2).unwrap(), 0);
        assert_eq!(slots.claim("b", None, 2).unwrap(), 1);
        assert!(slots.claim("c", None, 2).is_err());
        assert!(slots.claim("a", Some(&lease("q:0")), 2).is_err());
        assert_eq!(slots.release("a", Some("q:5")), None);
        assert_eq!(slots.claim("a", Some(&lease("q:5")), 2).unwrap(), 0);
        // Only the screen without a run is idle, and only a full computer closes one.
        assert_eq!(slots.oldest_idle(2).unwrap().0, "b");
        assert_eq!(slots.oldest_idle(3), None);
        assert_eq!(slots.release("a", Some("q:5")), Some(0));
        assert!(slots.claim("a", None, 2).is_err());
        slots.keep_warm("a", 0);
        tokio::time::advance(Duration::from_secs(1)).await;
        slots.with("b", |slot| slot.idle_at = Some(Instant::now()));
        assert_eq!(slots.oldest_idle(2).unwrap().0, "a");
        slots.release("b", None);
        slots.forget("b", 1);
        assert_eq!(slots.claim("c", None, 2).unwrap(), 1);
    }

    #[test]
    fn screens_of_an_earlier_boot_are_forgotten() {
        let screens = Screens::default();
        let computer = Computer {
            boot: Some("1".into()),
            slots: Slots::default(),
        };
        hold(&screens.computers).insert("c".into(), computer);
        assert!(screens.current("c", Some("1")).is_some());
        assert!(screens.current("c", None).is_some());
        assert!(screens.current("c", Some("2")).is_none());
        assert!(screens.slots("c").is_none());
    }
}
