//! US equity market calendar (NYSE/Nasdaq regular sessions), 2025–2027.
//!
//! Hard-coded from NYSE's published holiday and early-close schedule. Unplanned
//! closures (such as the 9 Jan 2025 national day of mourning) are added by hand;
//! `check_against_sessions` compares this table with the sessions an equities
//! API actually reports, so a missing entry shows up in the backtest.

use chrono::{Datelike, NaiveDate, NaiveTime, Weekday};

/// First and last day this table covers.
pub const COVERS_FROM: NaiveDate = ymd(2025, 1, 1);
pub const COVERS_TO: NaiveDate = ymd(2027, 12, 31);

const fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
    match NaiveDate::from_ymd_opt(y, m, d) {
        Some(d) => d,
        None => panic!("bad date"),
    }
}

/// Full-day closures on weekdays.
const HOLIDAYS: &[NaiveDate] = &[
    // 2025
    ymd(2025, 1, 1),
    ymd(2025, 1, 9), // national day of mourning, President Carter
    ymd(2025, 1, 20),
    ymd(2025, 2, 17),
    ymd(2025, 4, 18),
    ymd(2025, 5, 26),
    ymd(2025, 6, 19),
    ymd(2025, 7, 4),
    ymd(2025, 9, 1),
    ymd(2025, 11, 27),
    ymd(2025, 12, 25),
    // 2026
    ymd(2026, 1, 1),
    ymd(2026, 1, 19),
    ymd(2026, 2, 16),
    ymd(2026, 4, 3),
    ymd(2026, 5, 25),
    ymd(2026, 6, 19),
    ymd(2026, 7, 3), // Independence Day observed (4 July is a Saturday)
    ymd(2026, 9, 7),
    ymd(2026, 11, 26),
    ymd(2026, 12, 25),
    // 2027
    ymd(2027, 1, 1),
    ymd(2027, 1, 18),
    ymd(2027, 2, 15),
    ymd(2027, 3, 26),
    ymd(2027, 5, 31),
    ymd(2027, 6, 18), // Juneteenth observed
    ymd(2027, 7, 5),  // Independence Day observed
    ymd(2027, 9, 6),
    ymd(2027, 11, 25),
    ymd(2027, 12, 24), // Christmas observed
];

/// Sessions that close at 1:00 pm ET.
const EARLY_CLOSES: &[NaiveDate] = &[
    ymd(2025, 7, 3),
    ymd(2025, 11, 28),
    ymd(2025, 12, 24),
    ymd(2026, 11, 27),
    ymd(2026, 12, 24),
    ymd(2027, 11, 26),
];

pub const OPEN: NaiveTime = hm(9, 30);
pub const CLOSE: NaiveTime = hm(16, 0);
pub const EARLY_CLOSE: NaiveTime = hm(13, 0);

const fn hm(h: u32, m: u32) -> NaiveTime {
    match NaiveTime::from_hms_opt(h, m, 0) {
        Some(t) => t,
        None => panic!("bad time"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarError {
    OutOfRange(NaiveDate),
}

impl std::fmt::Display for CalendarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalendarError::OutOfRange(d) => write!(
                f,
                "{d} is outside the market calendar ({COVERS_FROM} to {COVERS_TO})"
            ),
        }
    }
}

impl std::error::Error for CalendarError {}

fn covered(d: NaiveDate) -> Result<(), CalendarError> {
    if (COVERS_FROM..=COVERS_TO).contains(&d) {
        Ok(())
    } else {
        Err(CalendarError::OutOfRange(d))
    }
}

/// Whether the market holds a regular session on `d`.
pub fn is_session(d: NaiveDate) -> Result<bool, CalendarError> {
    covered(d)?;
    Ok(!matches!(d.weekday(), Weekday::Sat | Weekday::Sun) && HOLIDAYS.binary_search(&d).is_err())
}

/// New York close time of the session on `d` (assumes `d` is a session).
pub fn close_time(d: NaiveDate) -> NaiveTime {
    if EARLY_CLOSES.binary_search(&d).is_ok() {
        EARLY_CLOSE
    } else {
        CLOSE
    }
}

/// Last session strictly before `d`.
pub fn previous_session(d: NaiveDate) -> Result<NaiveDate, CalendarError> {
    let mut x = d.pred_opt().ok_or(CalendarError::OutOfRange(d))?;
    while !is_session(x)? {
        x = x.pred_opt().ok_or(CalendarError::OutOfRange(x))?;
    }
    Ok(x)
}

/// First session strictly after `d`.
pub fn next_session(d: NaiveDate) -> Result<NaiveDate, CalendarError> {
    let mut x = d.succ_opt().ok_or(CalendarError::OutOfRange(d))?;
    while !is_session(x)? {
        x = x.succ_opt().ok_or(CalendarError::OutOfRange(x))?;
    }
    Ok(x)
}

/// Every session in `from..=to`.
pub fn sessions(from: NaiveDate, to: NaiveDate) -> Result<Vec<NaiveDate>, CalendarError> {
    let mut out = Vec::new();
    let mut d = from;
    while d <= to {
        if is_session(d)? {
            out.push(d);
        }
        d = d.succ_opt().ok_or(CalendarError::OutOfRange(d))?;
    }
    Ok(out)
}

/// Differences between this calendar and the session dates an API reported for
/// a liquid ticker over `from..=to`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CalendarCheck {
    /// The API has a bar, the calendar says closed.
    pub unexpected_sessions: Vec<NaiveDate>,
    /// The calendar says open, the API has no bar.
    pub missing_sessions: Vec<NaiveDate>,
}

impl CalendarCheck {
    pub fn is_clean(&self) -> bool {
        self.unexpected_sessions.is_empty() && self.missing_sessions.is_empty()
    }
}

pub fn check_against_sessions(
    from: NaiveDate,
    to: NaiveDate,
    reported: &[NaiveDate],
) -> Result<CalendarCheck, CalendarError> {
    let expected = sessions(from, to)?;
    let reported: std::collections::BTreeSet<_> = reported
        .iter()
        .copied()
        .filter(|d| (from..=to).contains(d))
        .collect();
    let expected_set: std::collections::BTreeSet<_> = expected.iter().copied().collect();
    Ok(CalendarCheck {
        unexpected_sessions: reported.difference(&expected_set).copied().collect(),
        missing_sessions: expected_set.difference(&reported).copied().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_weekdays() {
        for t in [HOLIDAYS, EARLY_CLOSES] {
            assert!(t.windows(2).all(|w| w[0] < w[1]));
            assert!(t
                .iter()
                .all(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun)));
        }
        // An early close is a session.
        assert!(EARLY_CLOSES.iter().all(|d| is_session(*d).unwrap()));
    }

    #[test]
    fn holidays_and_early_closes() {
        assert!(!is_session(ymd(2026, 11, 26)).unwrap()); // Thanksgiving
        assert!(is_session(ymd(2026, 11, 27)).unwrap());
        assert_eq!(close_time(ymd(2026, 11, 27)), EARLY_CLOSE);
        assert_eq!(close_time(ymd(2026, 11, 30)), CLOSE);
        assert!(!is_session(ymd(2026, 4, 3)).unwrap()); // Good Friday
        assert!(!is_session(ymd(2026, 7, 3)).unwrap());
        assert!(!is_session(ymd(2026, 11, 28)).unwrap()); // Saturday
    }

    #[test]
    fn neighbours() {
        assert_eq!(previous_session(ymd(2026, 4, 4)).unwrap(), ymd(2026, 4, 2));
        assert_eq!(next_session(ymd(2026, 5, 24)).unwrap(), ymd(2026, 5, 26));
        assert_eq!(next_session(ymd(2026, 11, 25)).unwrap(), ymd(2026, 11, 27));
    }

    #[test]
    fn out_of_range_is_an_error() {
        assert!(is_session(ymd(2024, 12, 31)).is_err());
        assert!(next_session(COVERS_TO).is_err());
    }

    #[test]
    fn check_finds_both_kinds_of_mismatch() {
        let from = ymd(2026, 11, 23);
        let to = ymd(2026, 11, 30);
        // Reported: everything right, plus a bar on Thanksgiving, minus 30 Nov.
        let reported = [23, 24, 25, 26, 27].map(|d| ymd(2026, 11, d));
        let c = check_against_sessions(from, to, &reported).unwrap();
        assert_eq!(c.unexpected_sessions, vec![ymd(2026, 11, 26)]);
        assert_eq!(c.missing_sessions, vec![ymd(2026, 11, 30)]);
        assert!(!c.is_clean());
    }
}
