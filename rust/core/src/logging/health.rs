//! Failures of the log collectors themselves, told to stderr at most every half minute.

use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::redaction::redact_text;
use crate::locks::hold;

const WINDOW: Duration = Duration::from_secs(30);

struct Reported {
    last: Option<Instant>,
    suppressed: u64,
}

static REPORTED: Mutex<Reported> = Mutex::new(Reported {
    last: None,
    suppressed: 0,
});

pub fn report_sink_error(message: &str) {
    let suppressed = {
        let mut reported = hold(&REPORTED);
        if reported.last.is_some_and(|last| last.elapsed() < WINDOW) {
            reported.suppressed += 1;
            return;
        }
        reported.last = Some(Instant::now());
        std::mem::take(&mut reported.suppressed)
    };
    let extra = if suppressed > 0 {
        format!(" ({suppressed} suppressed)")
    } else {
        String::new()
    };
    let _ = writeln!(
        std::io::stderr(),
        "log sink failed{extra} {}",
        redact_text(message)
    );
}
