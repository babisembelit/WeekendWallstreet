//! Live forecasts and their scores. A published live forecast is immutable
//! (N-1, enforced by the `forecasts_guard` trigger); these functions only
//! insert, and every insert is idempotent per weekend and stock.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use tokio_postgres::Client;

use crate::market::WeekendRow;
use crate::Result;

/// A point-in-time pool reading (depth), taken at forecast time.
#[derive(Debug, Clone, PartialEq)]
pub struct PointSnapshot {
    pub pool_id: i32,
    pub at: DateTime<Utc>,
    pub reserve_usd: Option<Decimal>,
    pub raw_id: i64,
}

pub async fn insert_point_snapshots(client: &Client, rows: &[PointSnapshot]) -> Result<u64> {
    if rows.is_empty() {
        return Ok(0);
    }
    let pid: Vec<_> = rows.iter().map(|r| r.pool_id).collect();
    let at: Vec<_> = rows.iter().map(|r| r.at).collect();
    let res: Vec<_> = rows.iter().map(|r| r.reserve_usd).collect();
    let raw: Vec<_> = rows.iter().map(|r| r.raw_id).collect();
    Ok(client
        .execute(
            "insert into pool_snapshots (pool_id, at, granularity, reserve_usd, raw_id)
             select x.pid, x.at, 'point', x.res, x.raw
             from unnest($1::int[], $2::timestamptz[], $3::numeric[], $4::bigint[])
                  as x(pid, at, res, raw)
             on conflict (pool_id, granularity, at) do nothing",
            &[&pid, &at, &res, &raw],
        )
        .await?)
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveRow {
    pub stock_id: i32,
    pub t_f: Decimal,
    pub t_s: Decimal,
    pub implied_gap: Decimal,
    pub label: &'static str,
    pub trust: serde_json::Value,
    pub inputs: serde_json::Value,
    pub raw_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Published {
    /// Newly frozen now.
    Now { forecasts: u64 },
    /// The weekend already had live forecasts; nothing was written.
    Already { forecasts: i64 },
}

/// Freezes a weekend's live forecasts in one transaction, published now.
/// The trigger rejects the whole batch if the Monday open has passed.
pub async fn publish_live(
    client: &mut Client,
    w: &WeekendRow,
    rows: &[LiveRow],
) -> Result<Published> {
    let tx = client.transaction().await?;
    let weekend_id: i32 = tx
        .query_one(
            "insert into weekends (friday_date, friday_close_at, cutoff_at, monday_session,
                                   monday_open_at, t_m_at, status)
             values ($1, $2, $3, $4, $5, $6, 'open')
             on conflict (friday_date) do update set t_m_at = coalesce(weekends.t_m_at, excluded.t_m_at)
             returning id",
            &[
                &w.friday_date,
                &w.friday_close_at,
                &w.cutoff_at,
                &w.monday_session,
                &w.monday_open_at,
                &w.t_m_at,
            ],
        )
        .await?
        .get(0);
    // Serialize concurrent runs (a scheduled run and a manual one) per weekend.
    tx.execute("select pg_advisory_xact_lock(1001, $1)", &[&weekend_id])
        .await?;
    let existing: i64 = tx
        .query_one(
            "select count(*) from forecasts where weekend_id = $1 and kind = 'live'",
            &[&weekend_id],
        )
        .await?
        .get(0);
    if existing > 0 {
        tx.commit().await?;
        return Ok(Published::Already {
            forecasts: existing,
        });
    }

    let sid: Vec<_> = rows.iter().map(|r| r.stock_id).collect();
    let t_f: Vec<_> = rows.iter().map(|r| r.t_f).collect();
    let t_s: Vec<_> = rows.iter().map(|r| r.t_s).collect();
    let gap: Vec<_> = rows.iter().map(|r| r.implied_gap).collect();
    let label: Vec<_> = rows.iter().map(|r| r.label).collect();
    let trust: Vec<_> = rows.iter().map(|r| r.trust.clone()).collect();
    let inputs: Vec<_> = rows.iter().map(|r| r.inputs.clone()).collect();
    let raw: Vec<String> = rows.iter().map(|r| int_array(&r.raw_ids)).collect();
    let n = tx
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, t_f, t_s, implied_gap, label,
                                    trust, inputs, raw_ids, published_at)
             select $1, x.sid, 'live', x.t_f, x.t_s, x.gap, x.label, x.trust, x.inputs,
                    x.raw::bigint[], now()
             from unnest($2::int[], $3::numeric[], $4::numeric[], $5::numeric[], $6::text[],
                         $7::jsonb[], $8::jsonb[], $9::text[])
                  as x(sid, t_f, t_s, gap, label, trust, inputs, raw)",
            &[
                &weekend_id,
                &sid,
                &t_f,
                &t_s,
                &gap,
                &label,
                &trust,
                &inputs,
                &raw,
            ],
        )
        .await?;
    tx.execute(
        "update weekends set status = 'forecast' where id = $1",
        &[&weekend_id],
    )
    .await?;
    tx.commit().await?;
    Ok(Published::Now { forecasts: n })
}

/// Postgres can't unnest an array of arrays into rows of arrays; send literals.
fn int_array(ids: &[i64]) -> String {
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    format!("{{{}}}", ids.join(","))
}

/// A frozen live forecast waiting for its score.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingForecast {
    pub forecast_id: i64,
    pub friday_date: NaiveDate,
    pub t_m_at: Option<DateTime<Utc>>,
    pub stock_id: i32,
    pub t_f: Decimal,
    pub t_s: Decimal,
    pub implied_gap: Decimal,
    pub inputs: serde_json::Value,
}

/// Live forecasts with no result yet, for weekends whose T_M time is before
/// `now`. Oldest weekend first.
pub async fn pending_live(client: &Client, now: DateTime<Utc>) -> Result<Vec<PendingForecast>> {
    let rows = client
        .query(
            "select f.id, w.friday_date, w.t_m_at, f.stock_id, f.t_f, f.t_s, f.implied_gap, f.inputs
             from forecasts f
             join weekends w on w.id = f.weekend_id
             left join results r on r.forecast_id = f.id
             where f.kind = 'live' and r.id is null and w.t_m_at < $1
             order by w.friday_date, f.stock_id",
            &[&now],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| PendingForecast {
            forecast_id: r.get(0),
            friday_date: r.get(1),
            t_m_at: r.get(2),
            stock_id: r.get(3),
            t_f: r.get(4),
            t_s: r.get(5),
            implied_gap: r.get(6),
            inputs: r.get(7),
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveResult {
    pub forecast_id: i64,
    pub t_m: Decimal,
    pub t_m_window: String,
    pub actual_gap: Decimal,
    pub hit: Option<bool>,
    pub abs_error: Decimal,
    pub naive_abs_error: Decimal,
    pub raw_ids: Vec<i64>,
}

/// Inserts results (a forecast already scored is left as it is) and marks
/// `friday_date` scored once every live forecast of it has a result.
pub async fn insert_live_results(
    client: &mut Client,
    friday_date: NaiveDate,
    rows: &[LiveResult],
) -> Result<u64> {
    let tx = client.transaction().await?;
    let fid: Vec<_> = rows.iter().map(|r| r.forecast_id).collect();
    let t_m: Vec<_> = rows.iter().map(|r| r.t_m).collect();
    let win: Vec<_> = rows.iter().map(|r| r.t_m_window.as_str()).collect();
    let gap: Vec<_> = rows.iter().map(|r| r.actual_gap).collect();
    let hit: Vec<_> = rows.iter().map(|r| r.hit).collect();
    let err: Vec<_> = rows.iter().map(|r| r.abs_error).collect();
    let naive: Vec<_> = rows.iter().map(|r| r.naive_abs_error).collect();
    let raw: Vec<String> = rows.iter().map(|r| int_array(&r.raw_ids)).collect();
    let n = tx
        .execute(
            "insert into results (forecast_id, t_m, t_m_window, actual_gap, hit, abs_error,
                                  naive_abs_error, raw_ids)
             select x.fid, x.t_m, x.win, x.gap, x.hit, x.err, x.naive, x.raw::bigint[]
             from unnest($1::bigint[], $2::numeric[], $3::text[], $4::numeric[], $5::bool[],
                         $6::numeric[], $7::numeric[], $8::text[])
                  as x(fid, t_m, win, gap, hit, err, naive, raw)
             on conflict (forecast_id) do nothing",
            &[&fid, &t_m, &win, &gap, &hit, &err, &naive, &raw],
        )
        .await?;
    tx.execute(
        "update weekends w set status = 'scored'
         where w.friday_date = $1
           and not exists (select 1 from forecasts f left join results r on r.forecast_id = f.id
                           where f.weekend_id = w.id and f.kind = 'live' and r.id is null)",
        &[&friday_date],
    )
    .await?;
    tx.commit().await?;
    Ok(n)
}
