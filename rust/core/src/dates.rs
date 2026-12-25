//! ISO dates and times as people and models write them. Mirrors
//! `packages/core/src/primitives/time.ts`.

use jiff::civil::DateTime;

use crate::js::{round, trim};
use crate::zones::Zone;

struct Wall {
    shown: DateTime,
    millis: i64,
    offset: Option<Offset>,
}

#[derive(Clone, Copy)]
struct Offset {
    minutes: i64,
    valid: bool,
}

/// The next `count` digits.
fn digits(rest: &mut &str, count: usize) -> Option<i64> {
    let (digits, after) = rest.split_at_checked(count)?;
    let number = digits.bytes().all(|byte| byte.is_ascii_digit());
    *rest = after;
    number.then(|| digits.parse().ok()).flatten()
}

fn skip(rest: &mut &str, wanted: char) -> Option<()> {
    *rest = rest.strip_prefix(wanted)?;
    Some(())
}

/// After a space, `Date` takes offsets no zone has.
fn offset(mut rest: &str, spaced: bool) -> Option<Offset> {
    if rest.eq_ignore_ascii_case("z") {
        return Some(Offset {
            minutes: 0,
            valid: true,
        });
    }
    let sign = match rest.split_at_checked(1)? {
        ("+", after) => {
            rest = after;
            1
        }
        ("-", after) => {
            rest = after;
            -1
        }
        _ => return None,
    };
    let hours = digits(&mut rest, 2)?;
    let joined = !rest.starts_with(':');
    let minutes = if rest.is_empty() {
        0
    } else {
        rest = rest.strip_prefix(':').unwrap_or(rest);
        digits(&mut rest, 2)?
    };
    let valid = (hours < 24 || spaced) && (minutes < 60 || (spaced && joined));
    rest.is_empty().then_some(Offset {
        minutes: sign * (hours * 60 + minutes),
        valid,
    })
}

/// The fields of a date or a time, or nothing when it is malformed or names an impossible one.
fn wall(text: &str) -> Option<Wall> {
    let mut rest = trim(text);
    let year = digits(&mut rest, 4)?;
    skip(&mut rest, '-')?;
    let month = digits(&mut rest, 2)?;
    skip(&mut rest, '-')?;
    let day = digits(&mut rest, 2)?;
    let (mut hour, mut minute, mut second, mut millis) = (0, 0, 0, 0);
    let mut written = None;
    if !rest.is_empty() {
        let spaced = rest.starts_with(' ');
        rest = rest.strip_prefix(['T', 't', ' '])?;
        hour = digits(&mut rest, 2)?;
        skip(&mut rest, ':')?;
        minute = digits(&mut rest, 2)?;
        if skip(&mut rest, ':').is_some() {
            second = digits(&mut rest, 2)?;
            if skip(&mut rest, '.').is_some() {
                let end = rest.find(|character: char| !character.is_ascii_digit());
                let (fraction, after) = rest.split_at(end.unwrap_or(rest.len()));
                let thousandths = format!("{fraction:0<3}");
                millis = digits(&mut thousandths.as_str(), 3).filter(|_| !fraction.is_empty())?;
                rest = after;
            }
        }
        if !rest.is_empty() {
            written = Some(offset(rest, spaced)?);
        }
    }
    let part = |number: i64| i8::try_from(number).ok();
    let (month, day) = (part(month)?, part(day)?);
    let (hour, minute, second) = (part(hour)?, part(minute)?, part(second)?);
    let year = i16::try_from(year).ok()?;
    Some(Wall {
        shown: DateTime::new(year, month, day, hour, minute, second, 0).ok()?,
        millis,
        offset: written,
    })
}

/// Whether a date or a time names a real day. One without an offset is read as written.
pub fn is_day(text: &str) -> bool {
    wall(text).is_some_and(|wall| wall.offset.is_none_or(|offset| offset.valid))
}

/// The moment a time with an offset names, in milliseconds since 1970.
pub fn instant(text: &str) -> Option<i64> {
    let wall = wall(text)?;
    let offset = wall.offset.filter(|offset| offset.valid)?;
    Some(Zone::or_utc("UTC").instant(wall.shown) + wall.millis - offset.minutes * 60_000)
}

/// How long something took, in milliseconds, as people read it. Mirrors `formatCompactDuration` in
/// `packages/core/src/routines/routine-runs.ts`.
pub fn compact(millis: f64) -> String {
    let seconds = round(millis / 1000.0);
    if millis < 1000.0 {
        format!("{}ms", round(millis))
    } else if millis < 10_000.0 {
        format!("{}s", round(millis / 100.0) / 10.0)
    } else if millis < 60_000.0 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", (seconds / 60.0).floor(), seconds % 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_real_days() {
        for real in [
            "2026-02-28",
            " 2024-02-29T23:59 ",
            "2026-01-01t10:00:05.5z",
            "2026-01-01 10:00+05",
            "2026-01-01 10:00+0575",
            "2026-01-01 10:00-24:01",
        ] {
            assert!(is_day(real), "{real}");
        }
        for unreal in [
            "",
            "2026-02-29",
            "2026-1-1",
            "2026-01-01T",
            "2026-01-01T24:00",
            "2026-01-01T10:00:00.",
            "2026-01-01T10:00+24:00",
            "2026-01-01T10:00+0575",
            "2026-01-01 10:00+05:75",
            "2026-01-01T10:00+5",
            "2026-01-01T10:00Z ago",
        ] {
            assert!(!is_day(unreal), "{unreal}");
        }
    }

    #[test]
    fn reads_moments() {
        assert_eq!(instant("1970-01-01T01:00:00.1239+01:00"), Some(123));
        assert_eq!(instant("1969-12-31T23:59:59.5Z"), Some(-500));
        assert_eq!(instant("1970-01-02T00:00-05:30"), Some(106_200_000));
        assert_eq!(instant("1970-01-01"), None);
    }
}
