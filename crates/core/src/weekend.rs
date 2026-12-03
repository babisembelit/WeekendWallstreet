//! Weekend windows in New York time, DST-aware (America/New_York).

use chrono::NaiveDate;

/// A weekend is identified by its Friday session date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WeekendId(pub NaiveDate);
