//! Cron expressions of five fields, matched on a clock that never changes. Follows the `croner`
//! package step by step, so that a schedule people saved keeps its runs. That includes how it
//! passes over the first days of a month when it looks for a day the month before does not have.

use crate::js::{finite_number, length, number_text};

/// Where croner gives up.
const LAST_YEAR: i64 = 3_000;
/// Every week of the month.
const ANY_WEEK: u8 = 0b1_1111;
const LAST_WEEK: u8 = 0b10_0000;
const ANY: u8 = ANY_WEEK | LAST_WEEK;

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const LENGTHS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Minute,
    Hour,
    Day,
    NearestWeekday,
    Month,
    Weekday,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
            Self::NearestWeekday => "nearestWeekdays",
            Self::Month => "month",
            Self::Weekday => "dayOfWeek",
        }
    }

    fn size(self) -> usize {
        match self {
            Self::Minute => 60,
            Self::Hour => 24,
            Self::Day | Self::NearestWeekday => 31,
            Self::Month => 12,
            Self::Weekday => 7,
        }
    }

    /// What is written for the first of them.
    fn first(self) -> f64 {
        match self {
            Self::Day | Self::NearestWeekday | Self::Month => 1.0,
            _ => 0.0,
        }
    }
}

/// `text` with every `from` in any letter case replaced. `from` is lower case.
fn replace(text: &str, from: &str, to: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut replaced = String::with_capacity(text.len());
    let mut done = 0;
    for (at, found) in lower.match_indices(from) {
        replaced += text.get(done..at).unwrap_or_default();
        replaced += to;
        done = at + found.len();
    }
    replaced + text.get(done..).unwrap_or_default()
}

fn has_w(text: &str) -> bool {
    text.contains(['W', 'w'])
}

/// The number text starts with.
fn leading(text: &str) -> Option<f64> {
    let end = text.find(|character: char| !character.is_ascii_digit());
    text.get(..end.unwrap_or(text.len()))?.parse().ok()
}

/// A field and which of the month's weeks it is about.
fn weeks(entry: &str, part: Part) -> Result<(&str, Option<&str>), String> {
    if let Some((days, weeks)) = entry.split_once('#') {
        let week = weeks.split('#').next().filter(|week| !week.is_empty());
        return if part == Part::Weekday {
            Ok((days, week))
        } else {
            Err("CronPattern: nth (#) only allowed in day-of-week field".to_owned())
        };
    }
    match entry.strip_suffix(['L', 'l']) {
        Some(days) if part == Part::Weekday => Ok((days, Some("L"))),
        Some(_) => Err("CronPattern: L modifier only allowed in day-of-week field (use L alone for day-of-month)".to_owned()),
        None => Ok((entry, None)),
    }
}

#[derive(Clone)]
pub struct Cron {
    minutes: [bool; 60],
    hours: [bool; 24],
    days: [bool; 31],
    nearest_weekdays: [bool; 31],
    months: [bool; 12],
    /// For each weekday the weeks of the month it counts in.
    weekdays: [u8; 7],
    last_day: bool,
    last_weekday: bool,
    any_day: bool,
    any_weekday: bool,
    both: bool,
}

impl Cron {
    /// Why it is refused is in the words people read.
    pub fn parse(cron: &str) -> Result<Self, String> {
        let parts: Vec<&str> = cron
            .split(crate::js::is_space)
            .filter(|part| !part.is_empty())
            .collect();
        let [minute, hour, day, month, weekday] = parts[..] else {
            return Err("Cron expressions must contain five fields".to_owned());
        };
        if cron.find(':').is_some_and(|at| at > 0) {
            return Err("Invalid ISO8601 passed to timezone parser.".to_owned());
        }
        let mut read = Self {
            minutes: [false; 60],
            hours: [false; 24],
            days: [false; 31],
            nearest_weekdays: [false; 31],
            months: [false; 12],
            weekdays: [0; 7],
            last_day: false,
            last_weekday: false,
            any_day: false,
            any_weekday: false,
            both: false,
        };
        let mut day = day.to_owned();
        if day.eq_ignore_ascii_case("lw") {
            read.last_weekday = true;
            day.clear();
        } else if day.contains(['L', 'l']) {
            read.last_day = true;
            day = replace(&day, "l", "");
        }
        read.any_day = day == "*";
        let mut month = month.to_owned();
        if length(&month) >= 3 {
            for (number, name) in (1..).zip(MONTHS) {
                month = replace(&month, name, &i32::to_string(&number));
            }
        }
        let mut weekday = weekday.to_owned();
        if length(&weekday) >= 3 {
            weekday = replace(&weekday, "-sun", "-7");
            for (number, name) in (0..).zip(WEEKDAYS) {
                weekday = replace(&weekday, name, &i32::to_string(&number));
            }
        }
        if let Some(also) = weekday.strip_prefix('+') {
            if also.is_empty() {
                return Err(
                    "CronPattern: Day-of-week field cannot be empty after '+' modifier.".to_owned(),
                );
            }
            read.both = true;
            weekday = also.to_owned();
        }
        read.any_weekday = weekday == "*";
        let fields = [
            (Part::Minute, minute.to_owned()),
            (Part::Hour, hour.to_owned()),
            (Part::Day, day),
            (Part::Month, month),
            (Part::Weekday, weekday),
        ];
        let fields = fields.map(|(part, text)| (part, text.replace('?', "*")));
        for (index, (part, text)) in (1..).zip(&fields) {
            let more = match part {
                Part::Day => "WwLl",
                Part::Weekday => "#Ll",
                _ => "",
            };
            let known = |character: char| {
                character.is_ascii_digit() || "/*,-".contains(character) || more.contains(character)
            };
            if !text.chars().all(known) {
                return Err(format!(
                    "CronPattern: configuration entry {index} ({text}) contains illegal characters."
                ));
            }
        }
        for (part, text) in &fields {
            read.field(*part, text)?;
        }
        Ok(read)
    }

    fn field(&mut self, part: Part, text: &str) -> Result<(), String> {
        for entry in text.split(',') {
            if entry == "*" {
                self.fill(part);
            } else if !entry.is_empty() {
                self.entry(part, entry)?;
            } else if part != Part::Day || !(self.last_day || self.last_weekday) {
                let name = part.name();
                return Err(format!(
                    "CronPattern: configuration entry {name} () is empty, check for trailing spaces."
                ));
            }
        }
        Ok(())
    }

    fn fill(&mut self, part: Part) {
        match part {
            Part::Minute => self.minutes.fill(true),
            Part::Hour => self.hours.fill(true),
            Part::Day => self.days.fill(true),
            Part::NearestWeekday => self.nearest_weekdays.fill(true),
            Part::Month => self.months.fill(true),
            Part::Weekday => self.weekdays.fill(ANY),
        }
    }

    fn entry(&mut self, part: Part, entry: &str) -> Result<(), String> {
        let (from, to, step, week) = match (entry.contains('-'), entry.contains('/')) {
            (true, true) => {
                if has_w(entry) {
                    return Err(
                        "CronPattern: Syntax error, W is not allowed in ranges with stepping."
                            .to_owned(),
                    );
                }
                let (days, week) = weeks(entry, part)?;
                let whole = |text: &str| {
                    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
                    leading(text).filter(|_| digits)
                };
                let read = days.split_once('/').and_then(|(range, step)| {
                    let (from, to) = range.split_once('-')?;
                    Some((whole(from)?, whole(to)?, whole(step)?))
                });
                let Some((from, to, step)) = read else {
                    return Err(format!(
                        "CronPattern: Syntax error, illegal range with stepping: '{entry}'"
                    ));
                };
                (from, to, Some(step), week)
            }
            (true, false) => {
                if has_w(entry) {
                    return Err(
                        "CronPattern: Syntax error, W is not allowed in a range.".to_owned()
                    );
                }
                let (days, week) = weeks(entry, part)?;
                let ends = days.split_once('-');
                let Some((from, to)) = ends.filter(|(_, to)| !to.contains('-')) else {
                    return Err(format!(
                        "CronPattern: Syntax error, illegal range: '{entry}'"
                    ));
                };
                let from =
                    leading(from).ok_or("CronPattern: Syntax error, illegal lower range (NaN)")?;
                let to =
                    leading(to).ok_or("CronPattern: Syntax error, illegal upper range (NaN)")?;
                (from, to, None, week)
            }
            (false, true) => {
                if has_w(entry) {
                    return Err(
                        "CronPattern: Syntax error, W is not allowed in parts with stepping."
                            .to_owned(),
                    );
                }
                let (days, week) = weeks(entry, part)?;
                let steps = days.split_once('/');
                let Some((of, step)) = steps.filter(|(_, step)| !step.contains('/')) else {
                    return Err(format!(
                        "CronPattern: Syntax error, illegal stepping: '{entry}'"
                    ));
                };
                if of != "*" {
                    let prefix = if of.is_empty() { "missing" } else { "numeric" };
                    return Err(format!(
                        "CronPattern: Syntax error, stepping with {prefix} prefix ('{entry}') is not allowed. Use wildcard (*/step) or range (min-max/step) instead."
                    ));
                }
                let step =
                    leading(step).ok_or("CronPattern: Syntax error, illegal stepping: (NaN)")?;
                let last = part.first() + part.size() as f64 - 1.0;
                (part.first(), last, Some(step), week)
            }
            (false, false) => {
                let (days, week) = weeks(entry, part)?;
                let part = if has_w(entry) {
                    if part != Part::Day {
                        return Err("CronPattern: Nearest weekday modifier (W) only allowed in day-of-month.".to_owned());
                    }
                    Part::NearestWeekday
                } else {
                    part
                };
                let name = part.name();
                let number = leading(days)
                    .ok_or_else(|| format!("CronPattern: {name} is not a number: '{entry}'"))?;
                return self.set(part, number, week);
            }
        };
        if from > to {
            return Err(format!(
                "CronPattern: From value is larger than to value: '{entry}'"
            ));
        }
        let size = part.size();
        match step {
            Some(0.0) => {
                return Err("CronPattern: Syntax error, illegal stepping: 0".to_owned());
            }
            Some(step) if step > size as f64 => {
                return Err(format!(
                    "CronPattern: Syntax error, steps cannot be greater than maximum value of part ({size})"
                ));
            }
            _ => {}
        }
        let mut number = from;
        while number <= to {
            self.set(part, number, week)?;
            number += step.unwrap_or(1.0);
        }
        Ok(())
    }

    fn set(&mut self, part: Part, number: f64, week: Option<&str>) -> Result<(), String> {
        let mut index = number - part.first();
        if part == Part::Weekday && number == 7.0 {
            index = 0.0;
        }
        if index < 0.0 || index >= part.size() as f64 {
            let (name, index) = (part.name(), number_text(index));
            return Err(format!("CronPattern: Invalid value for {name}: {index}"));
        }
        let index = index as usize;
        let days = match part {
            Part::Weekday => {
                let weeks = match week {
                    None => ANY,
                    Some("L" | "l") => LAST_WEEK,
                    Some(week) => {
                        let nth = finite_number(week).filter(|nth| (1.0..6.0).contains(nth));
                        let nth = nth.ok_or_else(|| {
                            format!("CronPattern: nth weekday out of range, should be 1-5 or L. Value: {week}, Type: string")
                        })?;
                        1 << (nth as u32 - 1)
                    }
                };
                if let Some(weekday) = self.weekdays.get_mut(index) {
                    *weekday |= weeks;
                }
                return Ok(());
            }
            Part::Minute => self.minutes.get_mut(index),
            Part::Hour => self.hours.get_mut(index),
            Part::Day => self.days.get_mut(index),
            Part::NearestWeekday => self.nearest_weekdays.get_mut(index),
            Part::Month => self.months.get_mut(index),
        };
        if let Some(day) = days {
            *day = true;
        }
        Ok(())
    }

    /// The first match after `wall`, both as milliseconds since 1970 on the unchanging clock.
    #[must_use]
    pub fn next(&self, wall: i64) -> Option<i64> {
        let mut at = Clock::at(wall.div_euclid(1_000) + 1);
        let mut unit = 0;
        loop {
            match at.find(self, unit) {
                Found::Same => {}
                Found::Later => {
                    at.reset_below(unit);
                    if at.settle() {
                        unit = unit.saturating_sub(1);
                        continue;
                    }
                }
                Found::Nothing => {
                    at.carry(unit);
                    unit = 0;
                    continue;
                }
            }
            unit += 1;
            if unit > SECOND {
                return Some(at.seconds() * 1_000);
            }
            if at.year >= LAST_YEAR {
                return None;
            }
        }
    }

    fn matches_day(&self, year: i64, month: i64, day: i64) -> bool {
        let last = last_day(year, month);
        let nearest = |wanted: i64| {
            let weekday = weekday(year, month, wanted);
            let nearest = match weekday {
                0 if wanted == last => wanted - 2,
                0 => wanted + 1,
                6 if wanted == 1 => wanted + 2,
                6 => wanted - 1,
                _ => wanted,
            };
            wanted <= last && nearest == day
        };
        let mut matches = at(&self.days, day - 1);
        let mut wanted = (1..).zip(&self.nearest_weekdays);
        matches = matches || wanted.any(|(wanted, set)| *set && nearest(wanted));
        if self.last_weekday {
            let back = match weekday(year, month, last) {
                0 => 2,
                6 => 1,
                _ => 0,
            };
            matches = matches || day == last - back;
        }
        matches = matches || (self.last_day && day == last);
        if self.any_weekday {
            return matches;
        }
        let weekday = weekday(year, month, day);
        let weeks = usize::try_from(weekday).ok();
        let weeks = weeks.and_then(|weekday| self.weekdays.get(weekday));
        let weeks = weeks.copied().unwrap_or(0);
        let counts = weeks & (1 << ((day - 1) / 7)) != 0;
        let counts = counts || (weeks & LAST_WEEK != 0 && day + 7 > last);
        if self.both || self.any_day {
            matches && counts
        } else {
            matches || counts
        }
    }
}

fn at(set: &[bool], index: i64) -> bool {
    let index = usize::try_from(index).ok();
    index
        .and_then(|index| set.get(index))
        .copied()
        .unwrap_or(false)
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn last_day(year: i64, month: i64) -> i64 {
    let length = usize::try_from(month)
        .ok()
        .and_then(|month| LENGTHS.get(month));
    length.copied().unwrap_or(31) + i64::from(month == 1 && is_leap(year))
}

/// Days since 1970. The month counts from 0, and a day may lie past its end.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years that start in March, so that the odd day is their last.
    let year = if month < 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 10) % 12) + 2) / 5 + day - 1;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + of_year
        - 719_468
}

/// From 0 for Sunday.
fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (days(year, month, day) + 4).rem_euclid(7)
}

const MONTH: usize = 0;
const DAY: usize = 1;
const HOUR: usize = 2;
const MINUTE: usize = 3;
const SECOND: usize = 4;

enum Found {
    Same,
    Later,
    Nothing,
}

/// A time whose fields may briefly show what no clock does.
struct Clock {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
}

impl Clock {
    fn at(seconds: i64) -> Self {
        let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
        let mut at = Self {
            year: 1970 + day.div_euclid(366),
            month: 0,
            day: 1,
            hour: second / 3_600,
            minute: second / 60 % 60,
            second: second % 60,
        };
        while days(at.year + 1, 0, 1) <= day {
            at.year += 1;
        }
        while at.month < 11 && days(at.year, at.month + 1, 1) <= day {
            at.month += 1;
        }
        at.day = day - days(at.year, at.month, 1) + 1;
        at
    }

    fn seconds(&self) -> i64 {
        let days = days(self.year, self.month, self.day);
        ((days * 24 + self.hour) * 60 + self.minute) * 60 + self.second
    }

    /// Turns fields that overflow into the time they name. Whether it may have changed any.
    fn settle(&mut self) -> bool {
        let length = usize::try_from(self.month).ok();
        let length = length.and_then(|month| LENGTHS.get(month));
        if length.is_some_and(|length| self.day <= *length) {
            return false;
        }
        self.year += self.month.div_euclid(12);
        self.month = self.month.rem_euclid(12);
        *self = Self::at(self.seconds());
        true
    }

    fn value(&mut self, unit: usize) -> &mut i64 {
        match unit {
            MONTH => &mut self.month,
            DAY => &mut self.day,
            HOUR => &mut self.hour,
            MINUTE => &mut self.minute,
            _ => &mut self.second,
        }
    }

    fn reset_below(&mut self, unit: usize) {
        for below in unit + 1..=SECOND {
            *self.value(below) = i64::from(below == DAY);
        }
    }

    /// Goes on to the start of the next larger unit.
    fn carry(&mut self, unit: usize) {
        self.reset_below(unit);
        *self.value(unit) = i64::from(unit == DAY);
        match unit {
            MONTH => self.year += 1,
            _ => *self.value(unit - 1) += 1,
        }
        self.settle();
    }

    fn find(&mut self, cron: &Cron, unit: usize) -> Found {
        let now = *self.value(unit);
        let (year, month) = (self.year, self.month);
        // A day is looked for up to the 31st in every month; one past its end then moves on.
        let (end, matches): (i64, &dyn Fn(i64) -> bool) = match unit {
            MONTH => (11, &|month| at(&cron.months, month)),
            DAY => (31, &|day| cron.matches_day(year, month, day)),
            HOUR => (23, &|hour| at(&cron.hours, hour)),
            MINUTE => (59, &|minute| at(&cron.minutes, minute)),
            _ => (59, &|second| second == 0),
        };
        match (now..=end).find(|value| matches(*value)) {
            None => Found::Nothing,
            Some(found) if found == now => Found::Same,
            Some(found) => {
                *self.value(unit) = found;
                Found::Later
            }
        }
    }
}
