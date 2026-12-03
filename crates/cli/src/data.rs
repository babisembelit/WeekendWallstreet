//! Moving data between the APIs, Neon and the engine.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Days, DurationRound, NaiveDate, TimeDelta, Utc};
use wws_core::price::Candle;
use wws_db::market::{self, BarRow, CandleRow, PoolRef};
use wws_db::Client;
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::massive::Massive;
use wws_ingest::{PgSink, RawSink};

use crate::engine::{Bar, PoolSeries, StockData};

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

pub fn ingest_bar_to_row(b: &wws_ingest::massive::DailyBar) -> BarRow {
    BarRow {
        session_date: b.session_date,
        open: b.open,
        high: b.high,
        low: b.low,
        close: b.close,
        volume: b.volume,
        raw_id: b.raw_id,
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
    pub tickers: usize,
    pub bars_added: u64,
    pub failures: Vec<String>,
}

/// Fetches each pool's hourly candles from where storage ends up to `until`.
pub async fn fetch_candles(
    client: &Client,
    cg: &CoinGecko,
    pools: &[PoolRef],
    until: DateTime<Utc>,
    stats: &mut FetchStats,
) -> Result<()> {
    let until = until.duration_trunc(TimeDelta::hours(1))?;
    let launch = LAUNCH.and_hms_opt(0, 0, 0).unwrap().and_utc();
    let sink = PgSink(client);
    for (i, p) in pools.iter().enumerate() {
        let from = match market::last_candle_at(client, p.id).await? {
            Some(last) => last + TimeDelta::hours(1),
            None => p.created_at.map_or(launch, |c| c.max(launch)),
        };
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

/// Fetches each stock's daily bars from where storage ends up to `until`.
pub async fn fetch_bars(
    client: &Client,
    massive: &Massive,
    stocks: &[(i32, String)],
    until: NaiveDate,
    stats: &mut FetchStats,
) -> Result<()> {
    let sink = PgSink(client);
    for (i, (stock_id, ticker)) in stocks.iter().enumerate() {
        let from = match market::last_bar_date(client, *stock_id).await? {
            Some(d) => d + Days::new(1),
            None => LAUNCH - Days::new(14),
        };
        if from > until {
            continue;
        }
        match massive.daily_bars(&sink, ticker, from, until).await {
            Ok(bars) => {
                let rows: Vec<BarRow> = bars.iter().map(ingest_bar_to_row).collect();
                stats.bars_added += market::insert_bars(client, *stock_id, &rows).await?;
                stats.tickers += 1;
            }
            Err(e) => stats.failures.push(format!("{ticker}: {e}")),
        }
        if (i + 1) % 10 == 0 {
            eprintln!("  bars: {}/{} tickers", i + 1, stocks.len());
        }
    }
    Ok(())
}

/// Builds engine inputs from storage for candles in `[from, to)` and bars in
/// `[bars_from, bars_to]`. Pools keep the order given (deepest first).
pub async fn load_stocks(
    client: &Client,
    pools: &[PoolRef],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    bars_from: NaiveDate,
    bars_to: NaiveDate,
) -> Result<Vec<StockData>> {
    let pool_ids: Vec<i32> = pools.iter().map(|p| p.id).collect();
    let mut candles: BTreeMap<i32, Vec<CandleRow>> = BTreeMap::new();
    for (pid, row) in market::load_candles(client, &pool_ids, from, to).await? {
        candles.entry(pid).or_default().push(row);
    }
    let mut stock_ids: Vec<i32> = pools.iter().map(|p| p.stock_id).collect();
    stock_ids.dedup();
    let mut bars: BTreeMap<i32, BTreeMap<NaiveDate, Bar>> = BTreeMap::new();
    for b in market::load_bars(client, &stock_ids, bars_from, bars_to).await? {
        bars.entry(b.stock_id).or_default().insert(
            b.bar.session_date,
            Bar {
                id: b.id,
                open: b.bar.open,
                close: b.bar.close,
                raw_id: b.bar.raw_id,
            },
        );
    }
    Ok(group(pools, &mut candles, &mut bars))
}

/// Groups pools by stock into engine inputs (shared by storage and fixtures).
pub fn group(
    pools: &[PoolRef],
    candles: &mut BTreeMap<i32, Vec<CandleRow>>,
    bars: &mut BTreeMap<i32, BTreeMap<NaiveDate, Bar>>,
) -> Vec<StockData> {
    let mut out: Vec<StockData> = Vec::new();
    for p in pools {
        if out.last().is_none_or(|s| s.stock_id != p.stock_id) {
            out.push(StockData {
                stock_id: p.stock_id,
                symbol: p.symbol.clone(),
                ticker: p.ticker.clone(),
                pools: Vec::new(),
                bars: bars.remove(&p.stock_id).unwrap_or_default(),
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

/// Candles in `[from, to)` and bars in `[bars_from, bars_to]`.
#[derive(Debug, Clone, Copy)]
pub struct Span {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub bars_from: NaiveDate,
    pub bars_to: NaiveDate,
}

/// Fetch through any sink: used by fixtures and tests that don't write to Neon.
pub async fn fetch_stock_window<S: RawSink>(
    sink: &S,
    cg: &CoinGecko,
    massive: &Massive,
    pools: &[PoolRef],
    span: Span,
) -> Result<(
    BTreeMap<i32, Vec<CandleRow>>,
    BTreeMap<i32, BTreeMap<NaiveDate, Bar>>,
)> {
    let mut candles = BTreeMap::new();
    for p in pools {
        let c = cg
            .pool_ohlcv_hour_range(sink, &p.address, &p.mint, span.from, span.to)
            .await?;
        candles.insert(p.id, c.iter().map(ingest_candle_to_row).collect());
    }
    let mut bars: BTreeMap<i32, BTreeMap<NaiveDate, Bar>> = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for p in pools {
        if !seen.insert(p.stock_id) {
            continue;
        }
        for (i, b) in massive
            .daily_bars(sink, &p.ticker, span.bars_from, span.bars_to)
            .await?
            .iter()
            .enumerate()
        {
            bars.entry(p.stock_id).or_default().insert(
                b.session_date,
                Bar {
                    // Fixture bars have no table id; number them per stock.
                    id: i64::from(p.stock_id) * 1000 + i as i64,
                    open: b.open,
                    close: b.close,
                    raw_id: b.raw_id,
                },
            );
        }
    }
    Ok((candles, bars))
}
