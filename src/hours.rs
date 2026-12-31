//! Working hours: when an agent may function. A schedule is off until the owner switches
//! it on, and it only ever restricts.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: i64 = 86_400;

pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Unix seconds now; a clock set before 1970 reads as the distant past, so nothing runs.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(i64::MIN / 4)
}

/// The day number (days since 1970-01-01) of a date in the Gregorian calendar.
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The date of a day number.
fn date_of(day: i64) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The day of the week, Monday as 0.
fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

fn digits(s: &str, n: usize) -> Option<i64> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn month_day(m: i64, d: i64, leap: bool) -> bool {
    let long = match m {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=long).contains(&d)
}

/// Minutes east of UTC from `Z`, `+01:00` or `-05:30`.
fn offset(s: &str) -> Option<i64> {
    if s == "Z" {
        return Some(0);
    }
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (h, m) = s.get(1..)?.split_once(':')?;
    let (h, m) = (digits(h, 2)?, digits(m, 2)?);
    (h <= 14 && m < 60).then_some(sign * (h * 60 + m))
}

/// A time like `2026-12-31T14:00:00Z` or `2026-12-31T15:00:00+01:00`, in Unix seconds.
pub fn parse_time(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let (time, zone) = rest.split_at(rest.find(['Z', '+', '-'])?);
    let d: Vec<&str> = date.split('-').collect();
    let t: Vec<&str> = time.split(':').collect();
    let ([y, m, d], [h, min, sec]) = (d.as_slice(), t.as_slice()) else {
        return None;
    };
    let (y, m, d) = (digits(y, 4)?, digits(m, 2)?, digits(d, 2)?);
    let (h, min, sec) = (digits(h, 2)?, digits(min, 2)?, digits(sec, 2)?);
    let day = day_number(y, m, d);
    if !(1..=12).contains(&m) || date_of(day) != (y, m, d) || h > 23 || min > 59 || sec > 59 {
        return None;
    }
    Some(day * DAY + h * 3600 + min * 60 + sec - offset(zone)? * 60)
}

/// The time zone a schedule is read in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// Minutes east of UTC, all year.
    Fixed(i64),
    /// Minutes east of UTC in winter, with the European Union's summer time.
    Summer(i64),
}

const ZONES: &[(&str, Zone)] = &[
    ("UTC", Zone::Fixed(0)),
    ("Europe/Lisbon", Zone::Summer(0)),
    ("Europe/London", Zone::Summer(0)),
    ("Europe/Dublin", Zone::Summer(0)),
    ("Europe/Amsterdam", Zone::Summer(60)),
    ("Europe/Berlin", Zone::Summer(60)),
    ("Europe/Brussels", Zone::Summer(60)),
    ("Europe/Budapest", Zone::Summer(60)),
    ("Europe/Copenhagen", Zone::Summer(60)),
    ("Europe/Luxembourg", Zone::Summer(60)),
    ("Europe/Madrid", Zone::Summer(60)),
    ("Europe/Oslo", Zone::Summer(60)),
    ("Europe/Paris", Zone::Summer(60)),
    ("Europe/Prague", Zone::Summer(60)),
    ("Europe/Rome", Zone::Summer(60)),
    ("Europe/Stockholm", Zone::Summer(60)),
    ("Europe/Vienna", Zone::Summer(60)),
    ("Europe/Warsaw", Zone::Summer(60)),
    ("Europe/Zurich", Zone::Summer(60)),
    ("Europe/Athens", Zone::Summer(120)),
    ("Europe/Bucharest", Zone::Summer(120)),
    ("Europe/Helsinki", Zone::Summer(120)),
    ("Europe/Riga", Zone::Summer(120)),
    ("Europe/Sofia", Zone::Summer(120)),
    ("Europe/Tallinn", Zone::Summer(120)),
    ("Europe/Vilnius", Zone::Summer(120)),
];

impl Zone {
    pub fn parse(s: &str) -> Result<Zone, String> {
        ZONES
            .iter()
            .find(|(n, _)| *n == s)
            .map(|(_, z)| *z)
            .or_else(|| offset(s).map(Zone::Fixed))
            .ok_or_else(|| {
                format!("the time zone {s:?} is not known: use a European city such as \"Europe/Amsterdam\", \"UTC\", or a fixed offset such as \"-05:00\"")
            })
    }

    fn minutes(self, t: i64) -> i64 {
        match self {
            Zone::Fixed(m) => m,
            Zone::Summer(m) => {
                let (year, _, _) = date_of(t.div_euclid(DAY));
                // summer time runs between 01:00 UTC on the last Sundays of March and October
                let last_sunday = |month| {
                    let end = day_number(year, month, 31);
                    (end - (weekday(end) as i64 + 1) % 7) * DAY + 3600
                };
                if (last_sunday(3)..last_sunday(10)).contains(&t) {
                    m + 60
                } else {
                    m
                }
            }
        }
    }

    /// The local day number and minute of the day.
    fn local(self, t: i64) -> (i64, i64) {
        let l = t + self.minutes(t) * 60;
        (l.div_euclid(DAY), l.rem_euclid(DAY) / 60)
    }

    /// A time as people write it, in this zone.
    pub fn show(self, t: i64) -> String {
        let (day, minute) = self.local(t);
        let (y, m, d) = date_of(day);
        let z = self.minutes(t);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}{}{:02}:{:02}",
            minute / 60,
            minute % 60,
            t.rem_euclid(60),
            if z < 0 { '-' } else { '+' },
            z.abs() / 60,
            z.abs() % 60
        )
    }
}

/// A date no agent works on: every year, or in one year.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Blocked {
    pub year: Option<i64>,
    pub month: i64,
    pub day: i64,
}

impl Blocked {
    pub fn parse(s: &str) -> Result<Blocked, String> {
        let bad = || {
            format!("a blocked date is \"12-25\" (every year) or \"2026-12-25\" (once), not {s:?}")
        };
        let parts: Vec<&str> = s.split('-').collect();
        let (year, m, d) = match parts.as_slice() {
            [m, d] => (None, *m, *d),
            [y, m, d] => (Some(digits(y, 4).ok_or_else(bad)?), *m, *d),
            _ => return Err(bad()),
        };
        let month = digits(m, 2).ok_or_else(bad)?;
        let day = digits(d, 2).ok_or_else(bad)?;
        let leap = year.is_none_or(|y| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0));
        if !month_day(month, day, leap) {
            return Err(bad());
        }
        Ok(Blocked { year, month, day })
    }
}

/// The hours an agent may function in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub enabled: bool,
    pub zone: Zone,
    /// Monday first.
    pub days: [bool; 7],
    /// Minutes of the day; `from` later than `to` runs over midnight into the next day.
    pub from: i64,
    pub to: i64,
    pub blocked: BTreeSet<Blocked>,
}

/// A time of day, `09:00` to `24:00`, in minutes.
pub fn parse_minute(s: &str) -> Result<i64, String> {
    s.split_once(':')
        .and_then(|(h, m)| Some((digits(h, 2)?, digits(m, 2)?)))
        .filter(|(h, m)| *m < 60 && (*h < 24 || (*h == 24 && *m == 0)))
        .map(|(h, m)| h * 60 + m)
        .ok_or_else(|| format!("a time of day is written like \"09:00\", not {s:?}"))
}

impl Schedule {
    /// Whether the schedule lets an agent function at `t`; if not, why.
    pub fn allows(&self, t: i64) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let (day, minute) = self.zone.local(t);
        let (y, m, d) = date_of(day);
        if self
            .blocked
            .iter()
            .any(|b| (b.month, b.day) == (m, d) && b.year.is_none_or(|x| x == y))
        {
            return Err(format!("{y:04}-{m:02}-{d:02} is a blocked date"));
        }
        let today = self.days[weekday(day)];
        let yesterday = self.days[weekday(day - 1)];
        let open = if self.from < self.to {
            today && (self.from..self.to).contains(&minute)
        } else {
            (today && minute >= self.from) || (yesterday && minute < self.to)
        };
        if open {
            return Ok(());
        }
        Err(format!(
            "it is {} {:02}:{:02}, and its hours are {:02}:{:02} to {:02}:{:02} on {}",
            DAYS[weekday(day)],
            minute / 60,
            minute % 60,
            self.from / 60,
            self.from % 60,
            self.to / 60,
            self.to % 60,
            DAYS.iter()
                .zip(self.days)
                .filter(|(_, on)| *on)
                .map(|(d, _)| *d)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

/// The clock of one run. The time is read afresh at every question, so hours can end while
/// a run goes on; a test may fix it.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub fixed: Option<i64>,
    /// When the run began.
    pub started: i64,
    /// The time of the last sealed run of this store, if there was one.
    pub last: Option<i64>,
}

impl Clock {
    pub fn new(fixed: Option<i64>, last: Option<i64>) -> Clock {
        Clock {
            fixed,
            started: fixed.unwrap_or_else(now),
            last,
        }
    }

    pub fn now(&self) -> i64 {
        self.fixed.unwrap_or_else(now)
    }

    /// The time, unless it is in doubt.
    pub fn sure(&self) -> Result<i64, String> {
        let t = self.now();
        let floor = self.last.unwrap_or(i64::MIN).max(self.started);
        if t < floor {
            return Err(format!(
                "the clock reads {}, earlier than {}, a time already logged: it has jumped backwards, so the time is in doubt (set the clock right, or run `annulus adopt` if the earlier time was the wrong one)",
                Zone::Fixed(0).show(t),
                Zone::Fixed(0).show(floor)
            ));
        }
        Ok(t)
    }
}
