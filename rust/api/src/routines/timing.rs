//! When a routine runs next, and when it ends. Mirrors
//! `packages/adapters/src/routines/routine-end.ts` and the scheduling half of
//! `apps/api/src/routines/routines.ts`.

use rakazo_core::routines::{Planned, Runs, is_one_shot};
use rakazo_core::zones::Zone;
use rakazo_db::value::Timestamp;

use super::{Routine, bad};
use crate::rpc::error::Error;

/// Whether a single run at a time of its own is mixed with a schedule that repeats.
pub fn is_mixed(crons: &[String]) -> bool {
    let is_once = |cron: &String| is_one_shot(std::slice::from_ref(cron));
    crons.len() > 1 && crons.iter().any(is_once)
}

/// The next run of schedules that repeat.
pub fn next(crons: &[String], zone: &str) -> Result<Timestamp, Error> {
    let invalid = || bad("Enter a valid cron expression.");
    let (zone, now) = (Zone::or_utc(zone), Timestamp::now().0);
    let runs = crons.iter().map(|cron| {
        let runs = Runs::new(cron, &zone).map_err(|_| invalid())?;
        runs.after(now).ok_or_else(invalid)
    });
    let runs = runs.collect::<Result<Vec<_>, _>>()?;
    runs.into_iter().min().map(Timestamp).ok_or_else(invalid)
}

/// Whether each schedule is a valid one that repeats.
pub fn all_repeat(crons: &[String]) -> bool {
    crons.iter().all(|cron| {
        let cron = std::slice::from_ref(cron);
        !is_one_shot(cron) && next(cron, "UTC").is_ok()
    })
}

pub fn repeats(crons: &[String], watches: bool) -> bool {
    watches || !crons.is_empty() && !is_one_shot(crons)
}

/// Whether the routine is on its last run, after which its end comes.
pub fn is_ending(routine: &Routine) -> bool {
    let repeats = repeats(&routine.crons, !routine.watch.is_nullish());
    routine.ends.is_some() && routine.active && routine.next_run.is_none() && repeats
}

/// The end, which keeps its local time in another zone.
pub fn end_in(ends: Option<Timestamp>, from: &str, to: &str) -> Option<Timestamp> {
    if from == to {
        return ends;
    }
    let planned = Planned {
        crons: Vec::new(),
        next_run: None,
        ends: ends.map(|at| at.0),
        active: false,
        watches: false,
    };
    let moved = planned.end_in(&Zone::or_utc(from), &Zone::or_utc(to));
    moved.map(Timestamp)
}

/// What a routine with an end is going to be.
pub struct Ending<'a> {
    pub ends: Option<Timestamp>,
    pub crons: &'a [String],
    pub watches: bool,
    pub next_run: Option<Timestamp>,
    /// Whether events start it too.
    pub events: bool,
}

impl Ending<'_> {
    /// Refuses an end the routine cannot have. `ends` and `runs` say that its end or its next run
    /// is new.
    pub fn check(&self, ends: bool, runs: bool) -> Result<(), Error> {
        let Some(end) = self.ends else {
            return Ok(());
        };
        let message = if is_one_shot(self.crons) {
            "A one-time routine ends once it runs."
        } else if !repeats(self.crons, self.watches) {
            "Only a repeating schedule or a watch can have an end date."
        } else if self.events {
            "A routine with webhook, Git, chat or email triggers can't have an end date."
        } else if ends && end <= Timestamp::now() {
            "The end date must be in the future."
        } else if (ends || runs) && self.next_run.is_some_and(|next| next > end) {
            "The end date is before the next run."
        } else {
            return Ok(());
        };
        Err(bad(message))
    }
}
