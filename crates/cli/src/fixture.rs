//! Recorded API responses for one weekend, so the golden replay test runs
//! offline against a mock server and must reproduce the same numbers forever.

use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use wws_core::weekend::WeekendWindow;
use wws_db::market::PoolRef;
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::{MemorySink, RawRecord};

use crate::data::{self, Span};
use crate::engine::{self, Outcome, Params};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixturePool {
    pub id: i32,
    pub stock_id: i32,
    pub symbol: String,
    pub ticker: String,
    pub mint: String,
    pub address: String,
    pub reserve_usd: Option<Decimal>,
    pub created_at: Option<DateTime<Utc>>,
}

impl From<&PoolRef> for FixturePool {
    fn from(p: &PoolRef) -> Self {
        Self {
            id: p.id,
            stock_id: p.stock_id,
            symbol: p.symbol.clone(),
            ticker: p.ticker.clone(),
            mint: p.mint.clone(),
            address: p.address.clone(),
            reserve_usd: p.reserve_usd,
            created_at: p.created_at,
        }
    }
}

impl From<&FixturePool> for PoolRef {
    fn from(p: &FixturePool) -> Self {
        Self {
            id: p.id,
            stock_id: p.stock_id,
            symbol: p.symbol.clone(),
            ticker: p.ticker.clone(),
            mint: p.mint.clone(),
            address: p.address.clone(),
            reserve_usd: p.reserve_usd,
            created_at: p.created_at,
        }
    }
}

/// One response, keyed by request path and query (no host, no key).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixtureResponse {
    pub source: String,
    pub path: String,
    pub params: serde_json::Map<String, serde_json::Value>,
    pub status: u16,
    pub body: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fixture {
    /// Last session before the weekend.
    pub weekend: NaiveDate,
    pub pools: Vec<FixturePool>,
    pub responses: Vec<FixtureResponse>,
}

/// Candles from enough before the first Friday close to price it, through
/// the last weekend's T_M candle.
pub fn span_for(first: &WeekendWindow, last: &WeekendWindow, p: &Params) -> Result<Span> {
    let lead = p.price.volume_window + p.price.max_staleness + chrono::TimeDelta::hours(2);
    Ok(Span {
        from: first.last_close_at - lead,
        to: last.t_m_at(p.t_m)?,
    })
}

/// Drops candles the replay doesn't need from a recorded OHLCV page, keeping
/// the newest one before `from` so paging stops exactly where it did live.
fn trim_ohlcv(body: &mut serde_json::Value, from: DateTime<Utc>) {
    let Some(list) = body
        .pointer_mut("/data/attributes/ohlcv_list")
        .and_then(|v| v.as_array_mut())
    else {
        return;
    };
    let from = from.timestamp();
    let at = |row: &serde_json::Value| row.get(0).and_then(|t| t.as_i64()).unwrap_or(i64::MIN);
    let newest_before = list.iter().map(at).filter(|t| *t < from).max();
    list.retain(|row| at(row) >= from || Some(at(row)) == newest_before);
}

fn to_response(r: &RawRecord, from: DateTime<Utc>) -> Result<FixtureResponse> {
    if r.source != wws_ingest::Source::CoinGecko {
        anyhow::bail!("fixtures hold CoinGecko responses only (N-9)");
    }
    let url = relative_path(&r.url, wws_ingest::coingecko::BASE_URL);
    let mut body: serde_json::Value =
        serde_json::from_str(&r.body).context("recorded body is not JSON")?;
    if url.ends_with("/ohlcv/hour") {
        trim_ohlcv(&mut body, from);
    }
    Ok(FixtureResponse {
        source: r.source.as_str().to_string(),
        path: url,
        params: r.params.as_object().cloned().unwrap_or_default(),
        status: r.status,
        body,
    })
}

/// `https://host/api/v3/a/b?x=1` with base `https://host/api/v3` -> `/a/b`.
fn relative_path(url: &str, base: &str) -> String {
    let no_query = url.split('?').next().unwrap_or(url);
    no_query.strip_prefix(base).unwrap_or(no_query).to_string()
}

/// Fetches one weekend's responses live (nothing is written to Neon) and
/// saves them as a fixture.
pub async fn record(
    pools: &[PoolRef],
    w: &WeekendWindow,
    p: &Params,
    cg: &CoinGecko,
    out: &Path,
) -> Result<usize> {
    let span = span_for(w, w, p)?;
    let sink = MemorySink::default();
    data::fetch_stock_window(&sink, cg, pools, span).await?;
    let responses = sink
        .records()
        .iter()
        .map(|r| to_response(r, span.from))
        .collect::<Result<Vec<_>>>()?;
    let fx = Fixture {
        weekend: w.id.0,
        pools: pools.iter().map(FixturePool::from).collect(),
        responses,
    };
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, serde_json::to_string(&fx)?)?;
    Ok(fx.responses.len())
}

/// Runs the engine for the fixture's weekend through clients pointed at a
/// server that serves the fixture's responses.
pub async fn replay(
    fx: &Fixture,
    w: &WeekendWindow,
    p: &Params,
    cg: &CoinGecko,
) -> Result<Vec<Outcome>> {
    let pools: Vec<PoolRef> = fx.pools.iter().map(PoolRef::from).collect();
    let sink = MemorySink::default();
    let mut candles = data::fetch_stock_window(&sink, cg, &pools, span_for(w, w, p)?).await?;
    let stocks = data::group(&pools, &mut candles);
    Ok(engine::run_weekend(w, &stocks, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_relative_to_base() {
        assert_eq!(
            relative_path(
                "https://pro-api.coingecko.com/api/v3/onchain/x?token=a",
                "https://pro-api.coingecko.com/api/v3"
            ),
            "/onchain/x"
        );
    }

    #[test]
    fn trim_keeps_window_and_one_before() {
        let mut b = serde_json::json!({"data": {"attributes": {"ohlcv_list": [
            [400, 1, 1, 1, 1, 1], [300, 1, 1, 1, 1, 1],
            [200, 1, 1, 1, 1, 1], [100, 1, 1, 1, 1, 1]
        ]}}});
        trim_ohlcv(&mut b, DateTime::from_timestamp(300, 0).unwrap());
        let kept: Vec<i64> = b["data"]["attributes"]["ohlcv_list"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[0].as_i64().unwrap())
            .collect();
        assert_eq!(kept, vec![400, 300, 200]);
    }
}
