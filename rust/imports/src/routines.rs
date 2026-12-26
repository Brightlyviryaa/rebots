//! The schedules of imported routines.

use std::slice::from_ref;
use std::time::{SystemTime, UNIX_EPOCH};

use rakazo_core::routines::{Runs, is_one_shot};
use rakazo_core::zones::Zone;

/// Whether each of these schedules can be read and one of them ever runs, as a routine is saved
/// only then. Those of a single run are left out of account.
pub fn has_run<'a>(crons: impl IntoIterator<Item = &'a str>) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.ok().and_then(|now| i64::try_from(now.as_millis()).ok());
    let zone = Zone::or_utc("UTC");
    let mut has_run = false;
    for cron in crons {
        if is_one_shot(from_ref(&cron.to_owned())) {
            continue;
        }
        let next = Runs::new(cron, &zone)
            .ok()
            .and_then(|runs| runs.after(now?));
        if next.is_none() {
            return false;
        }
        has_run = true;
    }
    has_run
}

/// A schedule that runs exactly this often, if there is one.
pub fn every(minutes: f64) -> Option<String> {
    let minutes = rakazo_core::js::safe_integer(minutes).filter(|minutes| *minutes > 0)?;
    let hours = minutes / 60;
    match minutes {
        ..60 if 60 % minutes == 0 => Some(format!("*/{minutes} * * * *")),
        1440 => Some("0 0 * * *".into()),
        60..1440 if minutes % 60 == 0 && 24 % hours == 0 => Some(format!("0 */{hours} * * *")),
        _ => None,
    }
}
