//! Moving data between the APIs, Neon and the engine.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, DurationRound, NaiveDate, TimeDelta, Utc};
use wws_core::price::Candle;
use wws_db::market::{self, CandleRow, PoolRef};
use wws_db::Client;
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::{PgSink, RawSink};

use crate::engine::{PoolSeries, StockData};

/// Friday 27 June 2025: the first xStocks candles on Solana.
pub const LAUNCH: NaiveDate = match NaiveDate::from_ymd_opt(2025, 6, 27) {
    Some(d) => d,
    None => panic!(),
};

/// Per stock: the `max_pools` deepest pools by registry reserve, plus the oldest
/// pool if it isn't among them (older weekends often live only there, Q-2).
pub fn select_pools(all: &[PoolRef], max_pools: usize) -> Vec<PoolRef> {
    let mut by_stock: BTreeMap<i32, Vec<&PoolRef>> = BTreeMap::new();
    for p in all {
        by_stock.entry(p.stock_id).or_default().push(p);
    }
    let mut out = Vec::new();
    for pools in by_stock.values() {
        // `all` is already deepest first within a stock.
        let mut chosen: Vec<&PoolRef> = pools.iter().take(max_pools).copied().collect();
        if let Some(oldest) = pools
            .iter()
            .filter(|p| p.created_at.is_some())
            .min_by_key(|p| p.created_at)
        {
            if !chosen.iter().any(|c| c.id == oldest.id) {
                chosen.push(oldest);
            }
        }
        out.extend(chosen.into_iter().cloned());
    }
    out
}

pub fn ingest_candle_to_row(c: &wws_ingest::coingecko::Candle) -> CandleRow {
    CandleRow {
        at: c.at,
        open: c.open,
        high: c.high,
        low: c.low,
        close: c.close,
        volume_usd: c.volume_usd,
        raw_id: c.raw_id,
    }
}

pub fn row_to_candle(r: &CandleRow) -> Candle {
    Candle {
        at: r.at,
        open: r.open,
        high: r.high,
        low: r.low,
        close: r.close,
        volume_usd: r.volume_usd,
    }
}

#[derive(Debug, Default)]
pub struct FetchStats {
    pub pools: usize,
    pub candles_added: u64,
    pub failures: Vec<String>,
}

/// Fetches each pool's hourly candles from where storage ends (or
/// `not_before`, if later) up to the last complete hour before `until`. The
/// candle in progress is never stored.
pub async fn fetch_candles(
    client: &Client,
    cg: &CoinGecko,
    pools: &[PoolRef],
    until: DateTime<Utc>,
    not_before: Option<DateTime<Utc>>,
    stats: &mut FetchStats,
) -> Result<()> {
    let until = until.duration_trunc(TimeDelta::hours(1))?;
    let launch = LAUNCH.and_hms_opt(0, 0, 0).unwrap().and_utc();
    let sink = PgSink(client);
    let ids: Vec<i32> = pools.iter().map(|p| p.id).collect();
    let last = market::last_candle_at_many(client, &ids).await?;
    for (i, p) in pools.iter().enumerate() {
        let from = match last.get(&p.id) {
            Some(last) => *last + TimeDelta::hours(1),
            None => p.created_at.map_or(launch, |c| c.max(launch)),
        };
        // Live jobs need only the weekend: skip older history a pool lacks.
        let from = not_before.map_or(from, |nb| from.max(nb));
        if from >= until {
            continue;
        }
        match cg
            .pool_ohlcv_hour_range(&sink, &p.address, &p.mint, from, until)
            .await
        {
            Ok(candles) => {
                let rows: Vec<CandleRow> = candles.iter().map(ingest_candle_to_row).collect();
                stats.candles_added += market::insert_candles(client, p.id, &rows).await?;
                stats.pools += 1;
            }
            Err(e) => stats
                .failures
                .push(format!("{} pool {}: {e}", p.symbol, p.address)),
        }
        if (i + 1) % 25 == 0 {
            eprintln!(
                "  candles: {}/{} pools, {} added",
                i + 1,
                pools.len(),
                stats.candles_added
            );
        }
    }
    Ok(())
}

/// Builds engine inputs from stored candles in `[from, to)`. Pools keep the
/// order given (deepest first).
pub async fn load_stocks(
    client: &Client,
    pools: &[PoolRef],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<StockData>> {
    let pool_ids: Vec<i32> = pools.iter().map(|p| p.id).collect();
    let mut candles: BTreeMap<i32, Vec<CandleRow>> = BTreeMap::new();
    for (pid, row) in market::load_candles(client, &pool_ids, from, to).await? {
        candles.entry(pid).or_default().push(row);
    }
    Ok(group(pools, &mut candles))
}

/// Groups pools by stock into engine inputs (shared by storage and fixtures).
pub fn group(pools: &[PoolRef], candles: &mut BTreeMap<i32, Vec<CandleRow>>) -> Vec<StockData> {
    let mut out: Vec<StockData> = Vec::new();
    for p in pools {
        if out.last().is_none_or(|s| s.stock_id != p.stock_id) {
            out.push(StockData {
                stock_id: p.stock_id,
                symbol: p.symbol.clone(),
                pools: Vec::new(),
                reserve_usd: None,
            });
        }
        let rows = candles.remove(&p.id).unwrap_or_default();
        out.last_mut().unwrap().pools.push(PoolSeries {
            address: p.address.clone(),
            candles: rows.iter().map(row_to_candle).collect(),
            raw_ids: rows.iter().map(|r| r.raw_id).collect(),
        });
    }
    out
}

/// Candles in `[from, to)`.
#[derive(Debug, Clone, Copy)]
pub struct Span {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

/// Fetch through any sink: used by fixtures and tests that don't write to Neon.
pub async fn fetch_stock_window<S: RawSink>(
    sink: &S,
    cg: &CoinGecko,
    pools: &[PoolRef],
    span: Span,
) -> Result<BTreeMap<i32, Vec<CandleRow>>> {
    let mut candles = BTreeMap::new();
    for p in pools {
        let c = cg
            .pool_ohlcv_hour_range(sink, &p.address, &p.mint, span.from, span.to)
            .await?;
        candles.insert(p.id, c.iter().map(ingest_candle_to_row).collect());
    }
    Ok(candles)
}
