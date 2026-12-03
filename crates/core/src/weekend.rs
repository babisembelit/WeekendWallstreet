//! Weekend windows: from the last close before a weekend to the next open,
//! built in America/New_York and stored in UTC (N-5, N-6).

use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use chrono_tz::America::New_York;

use crate::calendar::{self, CalendarError};

/// A weekend is identified by the last session before it (usually Friday;
/// Thursday when Friday is a holiday, e.g. Good Friday).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WeekendId(pub NaiveDate);

/// When the forecast is frozen (Q-10). Default proposal: Sunday 8:00 pm ET.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutoffRule {
    /// New York wall-clock time on the Sunday of the weekend.
    pub sunday_time: NaiveTime,
}

impl Default for CutoffRule {
    fn default() -> Self {
        Self {
            sunday_time: NaiveTime::from_hms_opt(20, 0, 0).unwrap(),
        }
    }
}

/// When the outcome T_M is read (Q-24). Default proposal: 11:00 am ET on the
/// next session, the close of the 10:00–11:00 candle. CoinGecko's hourly
/// candles start on the UTC hour, so this is the first full hourly candle that
/// starts after the 9:30 open in both EST and EDT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmRule {
    /// New York wall-clock time on the next session.
    pub at: NaiveTime,
}

impl Default for TmRule {
    fn default() -> Self {
        Self {
            at: NaiveTime::from_hms_opt(11, 0, 0).unwrap(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeekendWindow {
    pub id: WeekendId,
    /// Last session before the weekend.
    pub last_session: NaiveDate,
    /// Its close: 4:00 pm ET, or 1:00 pm ET on an early close.
    pub last_close_at: DateTime<Utc>,
    /// Forecast cutoff on the Sunday.
    pub cutoff_at: DateTime<Utc>,
    /// First session after the weekend (Tuesday after a Monday holiday).
    pub next_session: NaiveDate,
    /// 9:30 am ET on `next_session`.
    pub next_open_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeekendError {
    Calendar(CalendarError),
    NotASaturday(NaiveDate),
    /// A New York wall-clock time that doesn't exist or is ambiguous (DST).
    BadLocalTime(NaiveDate, NaiveTime),
}

impl From<CalendarError> for WeekendError {
    fn from(e: CalendarError) -> Self {
        WeekendError::Calendar(e)
    }
}

impl std::fmt::Display for WeekendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WeekendError::Calendar(e) => e.fmt(f),
            WeekendError::NotASaturday(d) => write!(f, "{d} is not a Saturday"),
            WeekendError::BadLocalTime(d, t) => {
                write!(f, "{d} {t} is not a single New York time")
            }
        }
    }
}

impl std::error::Error for WeekendError {}

/// New York wall-clock time to UTC.
pub fn ny(date: NaiveDate, time: NaiveTime) -> Result<DateTime<Utc>, WeekendError> {
    match New_York.from_local_datetime(&date.and_time(time)) {
        LocalResult::Single(t) => Ok(t.with_timezone(&Utc)),
        _ => Err(WeekendError::BadLocalTime(date, time)),
    }
}

impl WeekendWindow {
    /// The weekend containing `saturday`.
    pub fn for_saturday(saturday: NaiveDate, cutoff: CutoffRule) -> Result<Self, WeekendError> {
        if saturday.weekday() != Weekday::Sat {
            return Err(WeekendError::NotASaturday(saturday));
        }
        let sunday = saturday + Days::new(1);
        let last_session = calendar::previous_session(saturday)?;
        let next_session = calendar::next_session(sunday)?;
        Ok(Self {
            id: WeekendId(last_session),
            last_session,
            last_close_at: ny(last_session, calendar::close_time(last_session))?,
            cutoff_at: ny(sunday, cutoff.sunday_time)?,
            next_session,
            next_open_at: ny(next_session, calendar::OPEN)?,
        })
    }

    /// When T_M is read: `rule.at` New York time on the next session.
    pub fn t_m_at(&self, rule: TmRule) -> Result<DateTime<Utc>, WeekendError> {
        ny(self.next_session, rule.at)
    }

    /// Hours the market is shut over this weekend.
    pub fn closed_hours(&self) -> i64 {
        (self.next_open_at - self.last_close_at).num_hours()
    }
}

/// Every weekend whose Saturday falls in `from..=to`, oldest first.
pub fn weekends_between(
    from: NaiveDate,
    to: NaiveDate,
    cutoff: CutoffRule,
) -> Result<Vec<WeekendWindow>, WeekendError> {
    let mut sat = from;
    while sat.weekday() != Weekday::Sat {
        sat = sat + Days::new(1);
    }
    let mut out = Vec::new();
    while sat <= to {
        out.push(WeekendWindow::for_saturday(sat, cutoff)?);
        sat = sat + Days::new(7);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }
    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }
    fn w(y: i32, m: u32, day: u32) -> WeekendWindow {
        WeekendWindow::for_saturday(d(y, m, day), CutoffRule::default()).unwrap()
    }

    #[test]
    fn ordinary_winter_weekend() {
        let x = w(2026, 12, 5);
        assert_eq!(x.id, WeekendId(d(2026, 12, 4)));
        assert_eq!(x.last_close_at, utc("2026-12-04T21:00:00Z")); // 4 pm EST
        assert_eq!(x.cutoff_at, utc("2026-12-07T01:00:00Z")); // Sun 8 pm EST
        assert_eq!(x.next_open_at, utc("2026-12-07T14:30:00Z"));
        assert_eq!(x.closed_hours(), 65);
    }

    #[test]
    fn thanksgiving_early_close() {
        let x = w(2026, 11, 28);
        assert_eq!(x.last_close_at, utc("2026-11-27T18:00:00Z")); // 1 pm EST
        assert_eq!(x.next_open_at, utc("2026-11-30T14:30:00Z"));
        assert_eq!(x.closed_hours(), 68);
    }

    #[test]
    fn good_friday_uses_thursday() {
        let x = w(2026, 4, 4);
        assert_eq!(x.id, WeekendId(d(2026, 4, 2)));
        assert_eq!(x.last_close_at, utc("2026-04-02T20:00:00Z")); // 4 pm EDT
    }

    #[test]
    fn memorial_day_scores_against_tuesday() {
        let x = w(2026, 5, 23);
        assert_eq!(x.next_session, d(2026, 5, 26));
        assert_eq!(x.next_open_at, utc("2026-05-26T13:30:00Z"));
    }

    #[test]
    fn spring_forward_weekend() {
        // DST starts Sunday 8 March 2026, 2 am.
        let x = w(2026, 3, 7);
        assert_eq!(x.last_close_at, utc("2026-03-06T21:00:00Z")); // EST
        assert_eq!(x.cutoff_at, utc("2026-03-09T00:00:00Z")); // 8 pm EDT
        assert_eq!(x.next_open_at, utc("2026-03-09T13:30:00Z")); // EDT
        assert_eq!(x.closed_hours(), 64);
    }

    #[test]
    fn fall_back_weekend() {
        // DST ends Sunday 1 November 2026, 2 am.
        let x = w(2026, 10, 31);
        assert_eq!(x.last_close_at, utc("2026-10-30T20:00:00Z")); // EDT
        assert_eq!(x.cutoff_at, utc("2026-11-02T01:00:00Z")); // 8 pm EST
        assert_eq!(x.next_open_at, utc("2026-11-02T14:30:00Z")); // EST
        assert_eq!(x.closed_hours(), 66);
    }

    #[test]
    fn a_skipped_local_time_is_an_error_not_a_guess() {
        // 2:30 am on 8 March 2026 doesn't exist in New York.
        let rule = CutoffRule {
            sunday_time: NaiveTime::from_hms_opt(2, 30, 0).unwrap(),
        };
        assert!(matches!(
            WeekendWindow::for_saturday(d(2026, 3, 7), rule),
            Err(WeekendError::BadLocalTime(..))
        ));
    }

    #[test]
    fn listing_weekends() {
        let v = weekends_between(d(2026, 11, 1), d(2026, 11, 30), CutoffRule::default()).unwrap();
        let ids: Vec<_> = v.iter().map(|x| x.id.0).collect();
        assert_eq!(
            ids,
            vec![
                d(2026, 11, 6),
                d(2026, 11, 13),
                d(2026, 11, 20),
                d(2026, 11, 27)
            ]
        );
        assert!(WeekendWindow::for_saturday(d(2026, 11, 29), CutoffRule::default()).is_err());
    }

    #[test]
    fn t_m_is_eleven_new_york_on_the_next_session() {
        use chrono::TimeZone;
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        // December (EST): 11:00 ET = 16:00 UTC on Mon 14 Dec.
        let w = WeekendWindow::for_saturday(d(2026, 12, 12), CutoffRule::default()).unwrap();
        assert_eq!(
            w.t_m_at(TmRule::default()).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 14, 16, 0, 0).unwrap()
        );
        // Summer (EDT): 15:00 UTC; Labor Day 7 Sep 2026 moves it to Tuesday.
        let w = WeekendWindow::for_saturday(d(2026, 9, 5), CutoffRule::default()).unwrap();
        assert_eq!(
            w.t_m_at(TmRule::default()).unwrap(),
            Utc.with_ymd_and_hms(2026, 9, 8, 15, 0, 0).unwrap()
        );
    }
}
