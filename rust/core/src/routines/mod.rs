//! When routines run. Mirrors `packages/core/src/routines/schedule.ts`.

pub mod cron;
mod moving;
mod occurrences;

pub use moving::Planned;
pub use occurrences::{Routine, occurrences};

use crate::js::{finite_number, is_space, trim};
use crate::zones::Zone;
use cron::Cron;

const DAY_MS: i64 = 86_400_000;
const ONCE: &str = "@once";

/// Whether the schedule is a single run at a time of its own.
#[must_use]
pub fn is_one_shot(crons: &[String]) -> bool {
    matches!(crons, [cron] if trim(cron) == ONCE)
}

/// A schedule on a zone's clock.
pub struct Runs<'a> {
    cron: Cron,
    zone: &'a Zone,
}

impl<'a> Runs<'a> {
    pub fn new(cron: &str, zone: &'a Zone) -> Result<Self, String> {
        let cron = Cron::parse(cron)?;
        Ok(Self { cron, zone })
    }

    /// The first run after a moment, unless there is none.
    #[must_use]
    pub fn after(&self, from: i64) -> Option<i64> {
        let mut wall = self.zone.wall(from);
        loop {
            wall = self.cron.next(wall)?;
            // When clocks go back, the times of the second pass already ran in the first.
            let next = self.zone.schedule(wall);
            if next > from {
                return Some(next);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Minutes,
    Hours,
    Days,
}

/// How often a step runs that does not divide its hour, day or month, so that it counts from its
/// last run and not from the start of one.
#[must_use]
pub fn uneven_interval(cron: &str) -> Option<(i64, Unit)> {
    let fields: Vec<&str> = trim(cron)
        .split(is_space)
        .filter(|f| !f.is_empty())
        .collect();
    let step = |field: &str| {
        let digits = field.strip_prefix("*/")?;
        let whole = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        finite_number(digits).filter(|number| whole && *number > 0.0)
    };
    let (step, unit) = match fields[..] {
        [minute, "*", "*", "*", "*"] => (step(minute)?, Unit::Minutes),
        ["0", hour, "*", "*", "*"] => (step(hour)?, Unit::Hours),
        ["0", "0", day, "*", "*"] => (step(day)?, Unit::Days),
        _ => return None,
    };
    let uneven = match unit {
        Unit::Minutes => step <= 59.0 && 60.0 % step != 0.0,
        Unit::Hours => step <= 23.0 && 24.0 % step != 0.0,
        Unit::Days => step <= 31.0 && step != 1.0,
    };
    uneven.then_some((step as i64, unit))
}

/// The first time after `from` that is a whole number of days from `anchor`, before or after it.
#[must_use]
pub fn next_day_interval(days: i64, anchor: i64, from: i64, zone: &Zone) -> i64 {
    let start = |wall: i64| wall.div_euclid(DAY_MS) * DAY_MS;
    let anchor_wall = zone.wall(anchor);
    let anchor_day = start(anchor_wall);
    // Such schedules are written for midnight. A run that a clock change moved off it still counts
    // from there; any other keeps its own time of day.
    let of_day = if zone.schedule(anchor_day) == anchor {
        0
    } else {
        anchor_wall - anchor_day
    };
    let gap = days * DAY_MS;
    let mut steps = (start(zone.wall(from)) - anchor_day).div_euclid(gap);
    loop {
        let next = zone.schedule(anchor_day + steps * gap + of_day);
        if next > from {
            return next;
        }
        steps += 1;
    }
}
