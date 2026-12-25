//! The runs of a routine a calendar shows. Mirrors `packages/core/src/calendar/occurrences.ts`.

use std::collections::HashSet;

use super::{Runs, Unit, is_one_shot, next_day_interval, uneven_interval};
use crate::js::{is_space, trim};
use crate::zones::Zone;

const MOST: usize = 400;

pub struct Routine {
    pub crons: Vec<String>,
    pub timezone: String,
    pub next_run_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub created_at: i64,
}

fn at_most_daily(cron: &str) -> bool {
    let fields: Vec<&str> = cron.split(is_space).filter(|f| !f.is_empty()).collect();
    let [minute, hour, _, _, _] = fields[..] else {
        return false;
    };
    let up_to = |field: &str, most: f64| {
        let digits = field.bytes().all(|byte| byte.is_ascii_digit());
        digits && field.parse::<f64>().is_ok_and(|number| number <= most)
    };
    up_to(minute, 59.0) && up_to(hour, 23.0)
}

/// When an active routine runs from one moment until before another, if that is at most once a day.
/// Busier ones would only fill the calendar.
#[must_use]
pub fn occurrences(routine: &Routine, from: i64, to: i64) -> Vec<i64> {
    let crons = routine.crons.iter().map(|cron| trim(cron).to_owned());
    let crons: Vec<String> = crons.filter(|cron| !cron.is_empty()).collect();
    if is_one_shot(&crons) {
        let at = routine.next_run_at.filter(|at| (from..to).contains(at));
        let at = at.filter(|at| routine.ends_at.is_none_or(|end| *at <= end));
        return at.into_iter().collect();
    }
    if crons.is_empty() || !crons.iter().all(|cron| at_most_daily(cron)) {
        return Vec::new();
    }
    let zone = Zone::or_utc(&routine.timezone);
    let from = from.max(routine.created_at);
    let limit = routine.ends_at.map_or(to, |end| to.min(end + 1));
    let interval = match &crons[..] {
        [cron] => uneven_interval(cron).filter(|(_, unit)| *unit == Unit::Days),
        _ => None,
    };
    let interval = interval.zip(routine.next_run_at);
    let mut found = Vec::new();
    let mut days = HashSet::new();
    for cron in &crons {
        let Ok(runs) = Runs::new(cron, &zone) else {
            continue;
        };
        // A run right at the start counts.
        let mut last = from - 1;
        while found.len() < MOST {
            let next = match interval {
                Some(((step, _), anchor)) => Some(next_day_interval(step, anchor, last, &zone)),
                None => runs.after(last),
            };
            let Some(next) = next.filter(|next| *next < limit) else {
                break;
            };
            if !found.contains(&next) {
                if !days.insert(zone.local(next).date()) {
                    return Vec::new();
                }
                found.push(next);
            }
            last = next;
        }
    }
    found.sort_unstable();
    found
}
