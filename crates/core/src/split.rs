//! Tuning, holdout and live periods (TDD: Backtest and replay). Fixed on
//! 3 Dec 2026, before any backtest result on the T_M outcome existed.
//!
//! Floors, Q-11 and Q-12 are chosen on tuning weekends only. Headline numbers
//! come from the holdout, run once with committed parameters. Live weekends are
//! out of sample by construction.

use chrono::NaiveDate;
use serde::Serialize;

/// Launch weekends, left out of every period. xStocks began trading on
/// Solana on Mon 30 Jun 2025, so there was no Friday token price for the
/// 27 Jun weekend, and in the 3 Jul weekend (Thu close, Mon 7 Jul) the
/// arbitrage that re-pegs tokens to the stock was not working yet: there was
/// no re-peg to forecast. Chosen on tuning data, before the holdout ran.
pub const EXCLUDED: [NaiveDate; 2] = [date(2025, 6, 27), date(2025, 7, 3)];

/// Whether the weekend whose last session is `friday_date` is left out.
pub fn is_excluded(friday_date: NaiveDate) -> bool {
    EXCLUDED.contains(&friday_date)
}

/// Weekends whose last session is on or after this date are holdout.
pub const HOLDOUT_FROM: NaiveDate = date(2026, 7, 1);
/// Weekends whose last session is on or after this date are live.
pub const LIVE_FROM: NaiveDate = date(2026, 12, 1);

const fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    match NaiveDate::from_ymd_opt(y, m, d) {
        Some(x) => x,
        None => panic!("bad date"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Tuning,
    Holdout,
    Live,
}

impl Period {
    pub fn as_str(self) -> &'static str {
        match self {
            Period::Tuning => "tuning",
            Period::Holdout => "holdout",
            Period::Live => "live",
        }
    }
}

/// The period of the weekend whose last session is `friday_date`.
pub fn period_of(friday_date: NaiveDate) -> Period {
    if friday_date >= LIVE_FROM {
        Period::Live
    } else if friday_date >= HOLDOUT_FROM {
        Period::Holdout
    } else {
        Period::Tuning
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weekend::{weekends_between, CutoffRule};

    #[test]
    fn split_is_pinned() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        assert_eq!(period_of(d(2025, 6, 27)), Period::Tuning);
        assert_eq!(period_of(d(2026, 6, 26)), Period::Tuning);
        // Fri 3 Jul 2026 is a holiday: that weekend starts after Thursday's close.
        assert_eq!(period_of(d(2026, 7, 2)), Period::Holdout);
        assert_eq!(period_of(d(2026, 11, 27)), Period::Holdout);
        assert_eq!(period_of(d(2026, 12, 4)), Period::Live);
        assert_eq!(period_of(d(2026, 12, 11)), Period::Live);

        let all = weekends_between(d(2025, 6, 28), d(2026, 11, 28), CutoffRule::default()).unwrap();
        let count = |p| all.iter().filter(|w| period_of(w.id.0) == p).count();
        assert_eq!(all[0].id.0, d(2025, 6, 27));
        assert_eq!(count(Period::Tuning), 53);
        assert_eq!(count(Period::Holdout), 22);
        let first_holdout = all
            .iter()
            .find(|w| period_of(w.id.0) == Period::Holdout)
            .unwrap();
        assert_eq!(first_holdout.id.0, d(2026, 7, 2));
        let kept = all
            .iter()
            .filter(|w| period_of(w.id.0) == Period::Tuning && !is_excluded(w.id.0))
            .count();
        assert_eq!(kept, 51);
        assert!(EXCLUDED.iter().all(|e| all.iter().any(|w| w.id.0 == *e)));
    }
}
