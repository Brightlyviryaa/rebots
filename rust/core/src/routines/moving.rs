//! Routines that follow their owner to another time zone and keep their local times. Mirrors the
//! timing half of `packages/adapters/src/tools/schedule/schedule-timezone.ts`.

use jiff::civil::Time;

use super::{Runs, Unit, is_one_shot, uneven_interval};
use crate::js::{is_space, trim};
use crate::zones::Zone;

/// What a routine has planned.
pub struct Planned {
    pub crons: Vec<String>,
    pub next_run: Option<i64>,
    pub ends: Option<i64>,
    pub active: bool,
    /// It checks something at an interval of its own.
    pub watches: bool,
}

/// The moment another clock shows what this one shows now, to the second.
fn same_reading(at: i64, from: &Zone, to: &Zone) -> i64 {
    let shown = from.local(at);
    let time = shown.time();
    let whole = Time::new(time.hour(), time.minute(), time.second(), 0);
    to.instant(
        shown
            .with()
            .time(whole.unwrap_or(time))
            .build()
            .unwrap_or(shown),
    )
}

/// The first run after a moment of a schedule that repeats at most each minute.
fn first(cron: &str, after: i64, zone: &Zone) -> Option<i64> {
    let cron = trim(cron);
    let fields: Vec<&str> = cron
        .split(is_space)
        .filter(|field| !field.is_empty())
        .collect();
    let never = fields
        .first()?
        .strip_prefix("*/")
        .is_some_and(|step| !step.is_empty() && step.bytes().all(|digit| digit == b'0'));
    if fields.len() != 5 || never {
        return None;
    }
    Runs::new(cron, zone).ok()?.after(after)
}

/// Where a change of zone leaves the run that waits.
enum Carried {
    /// It runs then, which is the same local time or, for a fixed interval, the same moment.
    To(i64),
    /// Its time is over there, so the schedule goes on from now.
    Over,
    /// The schedule starts again with the first run from when this one was due.
    From(i64),
}

fn carried(cron: &str, due: i64, from: &Zone, to: &Zone, now: i64) -> Carried {
    let step = uneven_interval(cron);
    if step.is_some_and(|(_, unit)| unit != Unit::Days) {
        return Carried::To(due);
    }
    let local = same_reading(due, from, to);
    if step.is_none() && local > due {
        return Carried::From(due);
    }
    if local > now {
        Carried::To(local)
    } else {
        Carried::Over
    }
}

impl Planned {
    fn repeats(&self) -> bool {
        self.watches || !self.crons.is_empty() && !is_one_shot(&self.crons)
    }

    /// The next run once the routine is in the other zone. A single run is at a moment of its own
    /// and a watch checks at its interval, so neither moves.
    #[must_use]
    pub fn next_run_in(&self, from: &Zone, to: &Zone, now: i64) -> Option<i64> {
        let ended = self.ends.is_some() && self.next_run.is_none() && self.repeats();
        if !self.active || ended || self.watches || !self.repeats() {
            return self.next_run;
        }
        let waiting = self.next_run.filter(|due| *due > now);
        if let [cron] = &self.crons[..] {
            let after = match waiting.map(|due| carried(cron, due, from, to, now)) {
                Some(Carried::To(at)) => return Some(at),
                Some(Carried::From(due)) => due - 1,
                Some(Carried::Over) | None => now,
            };
            return first(cron, after, to).or(self.next_run);
        }
        let after = match waiting {
            Some(due) => match same_reading(due, from, to) {
                local if local > due => due - 1,
                local if local > now => return Some(local),
                _ => now,
            },
            None => now,
        };
        let repeating = self.crons.iter().filter(|cron| trim(cron) != super::ONCE);
        let runs = repeating.filter_map(|cron| Runs::new(cron, to).ok()?.after(after));
        runs.min().or(self.next_run)
    }

    /// The routine's end, which keeps its local time too.
    #[must_use]
    pub fn end_in(&self, from: &Zone, to: &Zone) -> Option<i64> {
        let ends = self.ends?;
        Some(same_reading(ends, from, to) + ends.rem_euclid(1_000))
    }
}
