//! Candles, daily bars and backtest output. Writes are batched with `unnest`:
//! Neon is a long round trip away from the machine running the jobs.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use tokio_postgres::{Client, GenericClient};

use crate::Result;

/// A pool of an in-scope stock, with what the backtest needs to fetch it.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolRef {
    pub id: i32,
    pub stock_id: i32,
    pub symbol: String,
    pub ticker: String,
    pub mint: String,
    pub address: String,
    pub reserve_usd: Option<Decimal>,
    pub created_at: Option<DateTime<Utc>>,
}

/// Every pool of every in-scope stock, deepest first within each stock.
pub async fn in_scope_pools(client: &Client) -> Result<Vec<PoolRef>> {
    let rows = client
        .query(
            "select p.id, s.id, s.symbol, s.ticker, s.solana_mint, p.pool_address,
                    p.reserve_usd, p.pool_created_at
             from pools p join stocks s on s.id = p.stock_id
             where s.in_scope and p.active and s.solana_mint is not null
             order by s.symbol, p.reserve_usd desc nulls last, p.id",
            &[],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| PoolRef {
            id: r.get(0),
            stock_id: r.get(1),
            symbol: r.get(2),
            ticker: r.get(3),
            mint: r.get(4),
            address: r.get(5),
            reserve_usd: r.get(6),
            created_at: r.get(7),
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct CandleRow {
    pub at: DateTime<Utc>,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume_usd: Decimal,
    pub raw_id: i64,
}

/// Start of the newest stored hourly candle for a pool.
pub async fn last_candle_at(client: &Client, pool_id: i32) -> Result<Option<DateTime<Utc>>> {
    Ok(client
        .query_one(
            "select max(at) from pool_snapshots where pool_id = $1 and granularity = '1h'",
            &[&pool_id],
        )
        .await?
        .get(0))
}

/// Inserts hourly candles; ones already stored are left alone. Returns rows added.
pub async fn insert_candles(client: &Client, pool_id: i32, rows: &[CandleRow]) -> Result<u64> {
    if rows.is_empty() {
        return Ok(0);
    }
    let at: Vec<_> = rows.iter().map(|r| r.at).collect();
    let o: Vec<_> = rows.iter().map(|r| r.open).collect();
    let h: Vec<_> = rows.iter().map(|r| r.high).collect();
    let l: Vec<_> = rows.iter().map(|r| r.low).collect();
    let c: Vec<_> = rows.iter().map(|r| r.close).collect();
    let v: Vec<_> = rows.iter().map(|r| r.volume_usd).collect();
    let raw: Vec<_> = rows.iter().map(|r| r.raw_id).collect();
    Ok(client
        .execute(
            "insert into pool_snapshots
                 (pool_id, granularity, at, open_usd, high_usd, low_usd, close_usd, volume_usd, raw_id)
             select $1, '1h', * from unnest($2::timestamptz[], $3::numeric[], $4::numeric[],
                                            $5::numeric[], $6::numeric[], $7::numeric[], $8::bigint[])
             on conflict (pool_id, granularity, at) do nothing",
            &[&pool_id, &at, &o, &h, &l, &c, &v, &raw],
        )
        .await?)
}

/// Hourly candles for these pools with `from <= at < to`, oldest first.
pub async fn load_candles(
    client: &Client,
    pool_ids: &[i32],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<(i32, CandleRow)>> {
    let rows = client
        .query(
            "select pool_id, at, open_usd, high_usd, low_usd, close_usd, volume_usd, raw_id
             from pool_snapshots
             where pool_id = any($1) and granularity = '1h' and at >= $2 and at < $3
             order by pool_id, at",
            &[&pool_ids, &from, &to],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get(0),
                CandleRow {
                    at: r.get(1),
                    open: r.get(2),
                    high: r.get(3),
                    low: r.get(4),
                    close: r.get(5),
                    volume_usd: r.get(6),
                    raw_id: r.get(7),
                },
            )
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarRow {
    pub session_date: NaiveDate,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Option<Decimal>,
    pub raw_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredBar {
    pub id: i64,
    pub stock_id: i32,
    pub bar: BarRow,
}

pub async fn last_bar_date(client: &Client, stock_id: i32) -> Result<Option<NaiveDate>> {
    Ok(client
        .query_one(
            "select max(session_date) from equity_bars where stock_id = $1",
            &[&stock_id],
        )
        .await?
        .get(0))
}

pub async fn insert_bars(client: &Client, stock_id: i32, rows: &[BarRow]) -> Result<u64> {
    if rows.is_empty() {
        return Ok(0);
    }
    let d: Vec<_> = rows.iter().map(|r| r.session_date).collect();
    let o: Vec<_> = rows.iter().map(|r| r.open).collect();
    let h: Vec<_> = rows.iter().map(|r| r.high).collect();
    let l: Vec<_> = rows.iter().map(|r| r.low).collect();
    let c: Vec<_> = rows.iter().map(|r| r.close).collect();
    let v: Vec<_> = rows.iter().map(|r| r.volume).collect();
    let raw: Vec<_> = rows.iter().map(|r| r.raw_id).collect();
    Ok(client
        .execute(
            "insert into equity_bars (stock_id, session_date, open, high, low, close, volume, raw_id)
             select $1, * from unnest($2::date[], $3::numeric[], $4::numeric[], $5::numeric[],
                                      $6::numeric[], $7::numeric[], $8::bigint[])
             on conflict (stock_id, session_date) do nothing",
            &[&stock_id, &d, &o, &h, &l, &c, &v, &raw],
        )
        .await?)
}

/// Daily bars for these stocks with `from <= session_date <= to`.
pub async fn load_bars(
    client: &Client,
    stock_ids: &[i32],
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<StoredBar>> {
    let rows = client
        .query(
            "select id, stock_id, session_date, open, high, low, close, volume, raw_id
             from equity_bars
             where stock_id = any($1) and session_date between $2 and $3
             order by stock_id, session_date",
            &[&stock_ids, &from, &to],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| StoredBar {
            id: r.get(0),
            stock_id: r.get(1),
            bar: BarRow {
                session_date: r.get(2),
                open: r.get(3),
                high: r.get(4),
                low: r.get(5),
                close: r.get(6),
                volume: r.get(7),
                raw_id: r.get(8),
            },
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeekendRow {
    pub friday_date: NaiveDate,
    pub friday_close_at: DateTime<Utc>,
    pub cutoff_at: DateTime<Utc>,
    pub monday_session: NaiveDate,
    pub monday_open_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BacktestScore {
    pub open_bar_id: i64,
    pub actual_open: Decimal,
    pub actual_gap: Decimal,
    pub hit: Option<bool>,
    pub abs_error: Decimal,
    pub naive_abs_error: Decimal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BacktestRow {
    pub friday_date: NaiveDate,
    pub stock_id: i32,
    pub c_f: Decimal,
    pub t_f: Decimal,
    pub t_s: Decimal,
    pub implied_gap: Decimal,
    pub label: &'static str,
    pub trust: serde_json::Value,
    pub inputs: serde_json::Value,
    pub raw_ids: Vec<i64>,
    pub score: Option<BacktestScore>,
}

/// Replaces all backtest forecasts and results with `rows`, in one transaction.
/// Weekends are upserted; a weekend that already has a live forecast keeps its
/// cutoff (the live forecast was frozen against it).
pub async fn replace_backtest(
    client: &mut Client,
    weekends: &[WeekendRow],
    rows: &[BacktestRow],
) -> Result<(u64, u64)> {
    let tx = client.transaction().await?;
    upsert_weekends(&tx, weekends).await?;
    tx.execute(
        "delete from results where forecast_id in (select id from forecasts where kind = 'backtest')",
        &[],
    )
    .await?;
    tx.execute("delete from forecasts where kind = 'backtest'", &[])
        .await?;

    let fd: Vec<_> = rows.iter().map(|r| r.friday_date).collect();
    let sid: Vec<_> = rows.iter().map(|r| r.stock_id).collect();
    let c_f: Vec<_> = rows.iter().map(|r| r.c_f).collect();
    let t_f: Vec<_> = rows.iter().map(|r| r.t_f).collect();
    let t_s: Vec<_> = rows.iter().map(|r| r.t_s).collect();
    let gap: Vec<_> = rows.iter().map(|r| r.implied_gap).collect();
    let label: Vec<_> = rows.iter().map(|r| r.label).collect();
    let trust: Vec<_> = rows.iter().map(|r| r.trust.clone()).collect();
    let inputs: Vec<_> = rows.iter().map(|r| r.inputs.clone()).collect();
    // Postgres can't unnest an array of arrays into rows of arrays; send literals.
    let raw: Vec<String> = rows
        .iter()
        .map(|r| {
            let ids: Vec<String> = r.raw_ids.iter().map(i64::to_string).collect();
            format!("{{{}}}", ids.join(","))
        })
        .collect();
    let n_forecasts = tx
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, c_f, t_f, t_s, implied_gap,
                                    label, trust, inputs, raw_ids)
             select w.id, x.sid, 'backtest', x.c_f, x.t_f, x.t_s, x.gap, x.label, x.trust,
                    x.inputs, x.raw::bigint[]
             from unnest($1::date[], $2::int[], $3::numeric[], $4::numeric[], $5::numeric[],
                         $6::numeric[], $7::text[], $8::jsonb[], $9::jsonb[], $10::text[])
                  as x(fd, sid, c_f, t_f, t_s, gap, label, trust, inputs, raw)
             join weekends w on w.friday_date = x.fd",
            &[
                &fd, &sid, &c_f, &t_f, &t_s, &gap, &label, &trust, &inputs, &raw,
            ],
        )
        .await?;

    let scored: Vec<_> = rows.iter().filter(|r| r.score.is_some()).collect();
    let s = |f: fn(&BacktestScore) -> Decimal| -> Vec<Decimal> {
        scored
            .iter()
            .map(|r| f(r.score.as_ref().unwrap()))
            .collect()
    };
    let s_fd: Vec<_> = scored.iter().map(|r| r.friday_date).collect();
    let s_sid: Vec<_> = scored.iter().map(|r| r.stock_id).collect();
    let bar: Vec<_> = scored
        .iter()
        .map(|r| r.score.as_ref().unwrap().open_bar_id)
        .collect();
    let hit: Vec<_> = scored
        .iter()
        .map(|r| r.score.as_ref().unwrap().hit)
        .collect();
    let n_results = tx
        .execute(
            "insert into results (forecast_id, open_bar_id, actual_open, actual_gap, hit,
                                  abs_error, naive_abs_error)
             select f.id, x.bar, x.open, x.gap, x.hit, x.err, x.naive
             from unnest($1::date[], $2::int[], $3::bigint[], $4::numeric[], $5::numeric[],
                         $6::bool[], $7::numeric[], $8::numeric[])
                  as x(fd, sid, bar, open, gap, hit, err, naive)
             join weekends w on w.friday_date = x.fd
             join forecasts f on f.weekend_id = w.id and f.stock_id = x.sid and f.kind = 'backtest'",
            &[
                &s_fd,
                &s_sid,
                &bar,
                &s(|x| x.actual_open),
                &s(|x| x.actual_gap),
                &hit,
                &s(|x| x.abs_error),
                &s(|x| x.naive_abs_error),
            ],
        )
        .await?;
    tx.commit().await?;
    Ok((n_forecasts, n_results))
}

async fn upsert_weekends(client: &impl GenericClient, weekends: &[WeekendRow]) -> Result<()> {
    let fd: Vec<_> = weekends.iter().map(|w| w.friday_date).collect();
    let fc: Vec<_> = weekends.iter().map(|w| w.friday_close_at).collect();
    let co: Vec<_> = weekends.iter().map(|w| w.cutoff_at).collect();
    let ms: Vec<_> = weekends.iter().map(|w| w.monday_session).collect();
    let mo: Vec<_> = weekends.iter().map(|w| w.monday_open_at).collect();
    client
        .execute(
            "insert into weekends (friday_date, friday_close_at, cutoff_at, monday_session,
                                   monday_open_at, status)
             select *, 'scored' from unnest($1::date[], $2::timestamptz[], $3::timestamptz[],
                                            $4::date[], $5::timestamptz[])
             on conflict (friday_date) do update set
                 friday_close_at = excluded.friday_close_at,
                 cutoff_at = excluded.cutoff_at,
                 monday_session = excluded.monday_session,
                 monday_open_at = excluded.monday_open_at
             where not exists (select 1 from forecasts f
                               where f.weekend_id = weekends.id and f.kind = 'live')",
            &[&fd, &fc, &co, &ms, &mo],
        )
        .await?;
    Ok(())
}
