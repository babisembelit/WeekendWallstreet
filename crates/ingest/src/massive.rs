//! Massive equity daily bars (free Basic plan: 5 calls/min, end-of-day data).

use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::America::New_York;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::http::{Fetcher, RetryPolicy};
use crate::num::decimal;
use crate::raw::{RawSink, Source};
use crate::{Error, Result};

pub const BASE_URL: &str = "https://api.massive.com";
/// 5 calls/min allows one per 12 s; keep a margin.
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(13);

/// One regular-session daily bar. `open` is the official open (Q-7, checked
/// against Nasdaq on 3 Dec 2026). Prices are unadjusted for splits.
#[derive(Debug, Clone, PartialEq)]
pub struct DailyBar {
    pub ticker: String,
    pub session_date: NaiveDate,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Option<Decimal>,
    pub raw_id: i64,
}

pub struct Massive {
    f: Fetcher,
}

impl Massive {
    pub fn new(api_key: &str) -> Result<Self> {
        Self::with_options(
            BASE_URL,
            api_key,
            DEFAULT_INTERVAL,
            RetryPolicy {
                // A 429 here means a minute's budget is gone; wait it out.
                base_backoff: Duration::from_secs(15),
                ..RetryPolicy::default()
            },
        )
    }

    pub fn with_options(
        base_url: &str,
        api_key: &str,
        interval: Duration,
        retry: RetryPolicy,
    ) -> Result<Self> {
        if api_key.trim().is_empty() {
            return Err(Error::Config("MASSIVE_API_KEY is empty".into()));
        }
        Ok(Self {
            f: Fetcher::new(
                Source::Massive,
                base_url,
                ("authorization", format!("Bearer {}", api_key.trim())),
                interval,
                retry,
            )?,
        })
    }

    /// Daily bars for `ticker` with `from <= session_date <= to`, oldest first.
    /// One call covers up to 50,000 bars, far more than two years of history.
    pub async fn daily_bars<S: RawSink>(
        &self,
        sink: &S,
        ticker: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<DailyBar>> {
        let got = self
            .f
            .get(
                sink,
                &format!("/v2/aggs/ticker/{ticker}/range/1/day/{from}/{to}"),
                &[
                    ("adjusted", "false".to_string()),
                    ("sort", "asc".to_string()),
                    ("limit", "50000".to_string()),
                ],
            )
            .await?;
        let v: Value = serde_json::from_str(&got.body)
            .map_err(|e| self.parse_err(got.raw_id, &e.to_string()))?;
        match v["status"].as_str() {
            Some("OK") | Some("DELAYED") => {}
            other => {
                return Err(self.parse_err(got.raw_id, &format!("status {other:?}")));
            }
        }
        if v.get("next_url").and_then(Value::as_str).is_some() {
            return Err(self.parse_err(got.raw_id, "unexpected next_url: range too large"));
        }
        let Some(results) = v.get("results").and_then(Value::as_array) else {
            return Ok(Vec::new()); // no sessions in range
        };
        results
            .iter()
            .map(|b| {
                bar(ticker, b, got.raw_id)
                    .ok_or_else(|| self.parse_err(got.raw_id, &format!("bad bar {b}")))
            })
            .collect()
    }

    fn parse_err(&self, raw_id: i64, message: &str) -> Error {
        Error::Parse {
            api: self.f.source(),
            raw_id,
            message: message.to_string(),
        }
    }
}

/// Bar timestamps are 00:00 New York time on the session day.
fn bar(ticker: &str, b: &Value, raw_id: i64) -> Option<DailyBar> {
    let ms = b["t"].as_i64()?;
    let session_date = DateTime::<Utc>::from_timestamp_millis(ms)?
        .with_timezone(&New_York)
        .date_naive();
    Some(DailyBar {
        ticker: ticker.to_string(),
        session_date,
        open: decimal(&b["o"])?,
        high: decimal(&b["h"])?,
        low: decimal(&b["l"])?,
        close: decimal(&b["c"])?,
        volume: decimal(&b["v"]),
        raw_id,
    })
}
