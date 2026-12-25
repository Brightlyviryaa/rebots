//! Time zones, read the way JavaScript reads them.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};

/// Names of old systems that JavaScript still knows, with the zone each stands for.
pub const OLD_NAMES: [(&str, &str); 43] = [
    ("ACT", "Australia/Darwin"),
    ("AET", "Australia/Sydney"),
    ("AGT", "America/Argentina/Buenos_Aires"),
    ("ART", "Africa/Cairo"),
    ("AST", "America/Anchorage"),
    ("BET", "America/Sao_Paulo"),
    ("BST", "Asia/Dhaka"),
    ("CAT", "Africa/Maputo"),
    ("CNT", "America/St_Johns"),
    ("CST", "America/Chicago"),
    ("CTT", "Asia/Shanghai"),
    ("EAT", "Africa/Nairobi"),
    ("ECT", "Europe/Paris"),
    ("IET", "America/Indiana/Indianapolis"),
    ("IST", "Asia/Kolkata"),
    ("JST", "Asia/Tokyo"),
    ("MIT", "Pacific/Apia"),
    ("NET", "Asia/Yerevan"),
    ("NST", "Pacific/Auckland"),
    ("PLT", "Asia/Karachi"),
    ("PNT", "America/Phoenix"),
    ("PRT", "America/Puerto_Rico"),
    ("PST", "America/Los_Angeles"),
    ("SST", "Pacific/Guadalcanal"),
    ("VST", "Asia/Ho_Chi_Minh"),
    ("US/Pacific-New", "America/Los_Angeles"),
    ("Canada/East-Saskatchewan", "America/Regina"),
    ("SystemV/AST4", "America/Puerto_Rico"),
    ("SystemV/AST4ADT", "America/Halifax"),
    ("SystemV/CST6", "America/Regina"),
    ("SystemV/CST6CDT", "America/Chicago"),
    ("SystemV/EST5", "America/Indiana/Indianapolis"),
    ("SystemV/EST5EDT", "America/New_York"),
    ("SystemV/HST10", "Pacific/Honolulu"),
    ("SystemV/MST7", "America/Phoenix"),
    ("SystemV/MST7MDT", "America/Denver"),
    ("SystemV/PST8", "Pacific/Pitcairn"),
    ("SystemV/PST8PDT", "America/Los_Angeles"),
    ("SystemV/YST9", "Pacific/Gambier"),
    ("SystemV/YST9YDT", "America/Anchorage"),
    ("GMT+0", "Etc/GMT"),
    ("GMT-0", "Etc/GMT"),
    ("GMT0", "Etc/GMT"),
];

/// The zone's name in the time zone database and its rules, in any letter case. Fixed offsets such
/// as `+02:00` have no name, and `Factory` is the zone of a clock nobody has set.
#[must_use]
pub fn find(name: &str) -> Option<(&'static str, &'static [u8])> {
    let old = OLD_NAMES
        .iter()
        .find(|(old, _)| old.eq_ignore_ascii_case(name));
    let name = old.map_or(name, |(_, current)| current);
    jiff_tzdb::get(name).filter(|(name, _)| *name != "Factory")
}

/// Offsets such as `+02:00`, `+0200` and `+02`.
fn fixed(name: &str) -> Option<TimeZone> {
    let (sign, digits) = match name.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    let (hours, minutes) = match digits.split_at_checked(2)? {
        (hours, "") => (hours, "00"),
        (hours, minutes) => (hours, minutes.strip_prefix(':').unwrap_or(minutes)),
    };
    let number = |text: &str, most: i32| {
        let digits = text.len() == 2 && text.bytes().all(|byte| byte.is_ascii_digit());
        let number = digits.then(|| text.parse::<i32>().ok()).flatten()?;
        (number <= most).then_some(number)
    };
    let seconds = number(hours, 23)? * 3_600 + number(minutes, 59)? * 60;
    Some(TimeZone::fixed(Offset::from_seconds(sign * seconds).ok()?))
}

/// The clock of one time zone.
pub struct Zone(TimeZone);

impl Zone {
    /// UTC for a name nothing knows.
    pub fn or_utc(name: &str) -> Self {
        let named = find(name).and_then(|(name, rules)| TimeZone::tzif(name, rules).ok());
        Self(named.or_else(|| fixed(name)).unwrap_or(TimeZone::UTC))
    }

    /// What the clock shows at a moment, in milliseconds since 1970.
    pub fn local(&self, millis: i64) -> DateTime {
        let moment = Timestamp::from_millisecond(millis).unwrap_or(Timestamp::UNIX_EPOCH);
        self.0.to_datetime(moment)
    }

    fn offset(&self, millis: i64) -> i64 {
        let moment = Timestamp::from_millisecond(millis).unwrap_or(Timestamp::UNIX_EPOCH);
        i64::from(self.0.to_offset(moment).seconds()) * 1_000
    }

    /// What the clock shows at a moment, as the milliseconds since 1970 at which UTC shows it.
    pub fn wall(&self, millis: i64) -> i64 {
        millis + self.offset(millis)
    }

    /// The moment something runs that is due when the clock shows this, given as `wall` does. A
    /// time the clock shows twice is the first, and for one it skips it is the end of the skip.
    pub fn schedule(&self, wall: i64) -> i64 {
        // No clock change that matters here is a day away.
        let day = 86_400_000;
        let before = wall - self.offset(wall - day);
        let after = wall - self.offset(wall + day);
        let (mut earlier, mut later) = (before.min(after), before.max(after));
        if let Some(moment) = [earlier, later]
            .into_iter()
            .find(|at| self.wall(*at) == wall)
        {
            return moment;
        }
        let offset = self.offset(earlier);
        while later - earlier > 1 {
            let middle = (earlier + later).div_euclid(2);
            if self.offset(middle) == offset {
                earlier = middle;
            } else {
                later = middle;
            }
        }
        later
    }

    /// The moment the clock shows this. A time it skips is as much later as the skip is long, and
    /// one it shows twice is the first.
    pub fn instant(&self, local: DateTime) -> i64 {
        let moment = self.0.to_ambiguous_timestamp(local).compatible();
        moment.map_or(0, Timestamp::as_millisecond)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_old_name_stands_for_a_zone_that_exists() {
        for (old, _) in OLD_NAMES {
            assert!(find(old).is_some(), "{old}");
        }
        assert!(find("factory").is_none());
        assert!(find("+02:00").is_none());
    }

    #[test]
    fn reads_offsets_and_falls_back_to_utc() {
        let hour = |name: &str| Zone::or_utc(name).local(0).time().hour();
        assert_eq!(hour("asia/jakarta"), 7);
        assert_eq!(hour("+05:30"), 5);
        assert_eq!(hour("-01"), 23);
        for unknown in ["", "Mars/Base", "+24:00", "+1:00", "+05:3", "UTC+3"] {
            assert_eq!(hour(unknown), 0, "{unknown}");
        }
    }
}
