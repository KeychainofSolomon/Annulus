//! Dates, zones and schedules, checked against known days.

use annulus::hours::*;

fn t(s: &str) -> i64 {
    parse_time(s).unwrap_or_else(|| panic!("{s}"))
}

#[test]
fn known_times() {
    assert_eq!(t("1970-01-01T00:00:00Z"), 0);
    assert_eq!(t("2000-02-29T12:00:00Z"), 951_825_600);
    assert_eq!(t("2026-12-31T15:00:00+01:00"), t("2026-12-31T14:00:00Z"));
    assert_eq!(t("2026-12-31T09:00:00-05:00"), t("2026-12-31T14:00:00Z"));
    for bad in [
        "2026-02-29T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-12-31T24:00:00Z",
        "2026-12-31T14:00:00",
        "2026-12-31 14:00:00Z",
        "2026-12-31T14:00Z",
        "+026-12-31T14:00:00Z",
        "2026-12-31T14:00:00+0100",
        "",
    ] {
        assert_eq!(parse_time(bad), None, "{bad}");
    }
}

#[test]
fn summer_time_begins_and_ends_on_the_last_sundays() {
    let z = Zone::parse("Europe/Amsterdam").unwrap();
    for (at, shown) in [
        ("2026-03-29T00:59:59Z", "2026-03-29T01:59:59+01:00"),
        ("2026-03-29T01:00:00Z", "2026-03-29T03:00:00+02:00"),
        ("2026-10-25T00:59:59Z", "2026-10-25T02:59:59+02:00"),
        ("2026-10-25T01:00:00Z", "2026-10-25T02:00:00+01:00"),
        ("2024-03-31T01:00:00Z", "2024-03-31T03:00:00+02:00"),
        ("2027-10-31T01:00:00Z", "2027-10-31T02:00:00+01:00"),
    ] {
        assert_eq!(z.show(t(at)), shown);
    }
    assert_eq!(
        Zone::parse("-05:30").unwrap().show(0),
        "1969-12-31T18:30:00-05:30"
    );
    for bad in ["Amsterdam", "europe/amsterdam", "+15:00", "+1:00", ""] {
        assert!(Zone::parse(bad).is_err(), "{bad}");
    }
}

fn schedule(days: &[usize], from: i64, to: i64) -> Schedule {
    let mut on = [false; 7];
    days.iter().for_each(|d| on[*d] = true);
    Schedule {
        enabled: true,
        zone: Zone::Fixed(0),
        days: on,
        from,
        to,
        blocked: Default::default(),
    }
}

#[test]
fn hours_over_midnight_belong_to_the_day_they_began() {
    // Friday 22:00 to Saturday 06:00
    let s = schedule(&[4], 22 * 60, 6 * 60);
    for (at, open) in [
        ("2026-11-06T21:59:59Z", false),
        ("2026-11-06T22:00:00Z", true),
        ("2026-11-07T05:59:59Z", true),
        ("2026-11-07T06:00:00Z", false),
        ("2026-11-07T22:00:00Z", false),
        ("2026-11-06T05:00:00Z", false),
    ] {
        assert_eq!(s.allows(t(at)).is_ok(), open, "{at}");
    }
}

#[test]
fn a_blocked_date_is_blocked_whole_every_year_or_once() {
    let mut s = schedule(&[0, 1, 2, 3, 4, 5, 6], 0, 24 * 60);
    s.blocked.insert(Blocked::parse("12-25").unwrap());
    s.blocked.insert(Blocked::parse("2026-11-03").unwrap());
    for (at, open) in [
        ("2026-12-24T23:59:59Z", true),
        ("2026-12-25T00:00:00Z", false),
        ("2027-12-25T23:59:59Z", false),
        ("2027-12-26T00:00:00Z", true),
        ("2026-11-03T12:00:00Z", false),
        ("2027-11-03T12:00:00Z", true),
    ] {
        assert_eq!(s.allows(t(at)).is_ok(), open, "{at}");
    }
    assert!(Blocked::parse("02-29").is_ok());
    for bad in ["2026-02-29", "02-30", "13-01", "1-1", "christmas"] {
        assert!(Blocked::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn no_days_means_never() {
    let s = schedule(&[], 0, 24 * 60);
    assert!((0..14).all(|d| s.allows(d * 43_200).is_err()));
}

#[test]
fn a_clock_behind_the_last_run_is_in_doubt() {
    assert!(Clock::new(Some(100), Some(101)).sure().is_err());
    assert_eq!(Clock::new(Some(101), Some(101)).sure(), Ok(101));
    assert_eq!(Clock::new(Some(5), None).sure(), Ok(5));
}
