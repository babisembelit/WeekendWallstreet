//! US equity market calendar (NYSE/Nasdaq regular sessions), 2025–2027.
//!
//! Hard-coded from NYSE's published holiday and early-close schedule. Unplanned
//! closures (such as the 9 Jan 2025 national day of mourning) are added by hand.
//! No equities API is used (N-9): the tests below pin each year against the
//! published schedule, so a change to the table has to be deliberate.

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

    /// NYSE's published 2026 schedule, holiday by holiday. The weekends in the
    /// backtest and the live weekends all fall in 2025-2026.
    #[test]
    fn matches_nyse_published_2026_schedule() {
        let closed = [
            (1, 1),   // New Year's Day
            (1, 19),  // Martin Luther King, Jr. Day
            (2, 16),  // Washington's Birthday
            (4, 3),   // Good Friday
            (5, 25),  // Memorial Day
            (6, 19),  // Juneteenth
            (7, 3),   // Independence Day (observed)
            (9, 7),   // Labor Day
            (11, 26), // Thanksgiving Day
            (12, 25), // Christmas Day
        ];
        let listed: Vec<_> = HOLIDAYS
            .iter()
            .filter(|d| d.year() == 2026)
            .copied()
            .collect();
        assert_eq!(listed, closed.map(|(m, d)| ymd(2026, m, d)));
        let early: Vec<_> = EARLY_CLOSES
            .iter()
            .filter(|d| d.year() == 2026)
            .copied()
            .collect();
        // Day after Thanksgiving and Christmas Eve, both 1:00 pm ET.
        assert_eq!(early, vec![ymd(2026, 11, 27), ymd(2026, 12, 24)]);
        // 261 weekdays in 2026, less 10 holidays.
        assert_eq!(
            sessions(ymd(2026, 1, 1), ymd(2026, 12, 31)).unwrap().len(),
            251
        );
    }

    /// NYSE's 2025 schedule, including the 9 Jan national day of mourning.
    #[test]
    fn matches_nyse_published_2025_schedule() {
        let listed: Vec<_> = HOLIDAYS
            .iter()
            .filter(|d| d.year() == 2025)
            .copied()
            .collect();
        let closed = [
            (1, 1),
            (1, 9),
            (1, 20),
            (2, 17),
            (4, 18),
            (5, 26),
            (6, 19),
            (7, 4),
            (9, 1),
            (11, 27),
            (12, 25),
        ];
        assert_eq!(listed, closed.map(|(m, d)| ymd(2025, m, d)));
        let early: Vec<_> = EARLY_CLOSES
            .iter()
            .filter(|d| d.year() == 2025)
            .copied()
            .collect();
        assert_eq!(
            early,
            vec![ymd(2025, 7, 3), ymd(2025, 11, 28), ymd(2025, 12, 24)]
        );
    }
}
