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

/// One weekend's live forecasts as published, with scores if any. Prices are
/// the stored numeric text, exactly as the site's API shows them.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveView {
    pub symbol: String,
    pub label: String,
    pub t_f: String,
    pub t_s: String,
    pub implied_gap: String,
    pub gap: Decimal,
    pub failed: Vec<String>,
    pub actual_gap: Option<Decimal>,
    pub hit: Option<bool>,
    pub abs_error: Option<Decimal>,
    pub naive_abs_error: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveWeekend {
    pub id: i32,
    pub friday_date: NaiveDate,
    pub cutoff_at: DateTime<Utc>,
    pub monday_session: NaiveDate,
    pub status: String,
    pub rows: Vec<LiveView>,
}

/// The weekend and its live forecasts, sorted by symbol. None if the weekend
/// has no live forecasts.
pub async fn live_weekend(client: &Client, friday: NaiveDate) -> Result<Option<LiveWeekend>> {
    let Some(w) = client
        .query_opt(
            "select id, friday_date, cutoff_at, monday_session, status
             from weekends where friday_date = $1",
            &[&friday],
        )
        .await?
    else {
        return Ok(None);
    };
    let id: i32 = w.get(0);
    let rows = client
        .query(
            "select s.symbol, f.label, f.t_f::text, f.t_s::text, f.implied_gap::text,
                    f.implied_gap,
                    coalesce(array(select jsonb_array_elements_text(f.trust->'result'->'failed')),
                             '{}'::text[]),
                    r.actual_gap, r.hit, r.abs_error, r.naive_abs_error
             from forecasts f
             join stocks s on s.id = f.stock_id
             left join results r on r.forecast_id = f.id
             where f.weekend_id = $1 and f.kind = 'live'
             order by s.symbol",
            &[&id],
        )
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(LiveWeekend {
        id,
        friday_date: w.get(1),
        cutoff_at: w.get(2),
        monday_session: w.get(3),
        status: w.get(4),
        rows: rows
            .iter()
            .map(|r| LiveView {
                symbol: r.get(0),
                label: r.get(1),
                t_f: r.get(2),
                t_s: r.get(3),
                implied_gap: r.get(4),
                gap: r.get(5),
                failed: r.get(6),
                actual_gap: r.get(7),
                hit: r.get(8),
                abs_error: r.get(9),
                naive_abs_error: r.get(10),
            })
            .collect(),
    }))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Anchor {
    pub scheme: String,
    pub hash: String,
    pub memo: String,
    pub cluster: String,
    pub signature: String,
    pub payer: String,
    pub anchored_at: DateTime<Utc>,
}

pub async fn anchor_for(client: &Client, weekend_id: i32) -> Result<Option<Anchor>> {
    Ok(client
        .query_opt(
            "select scheme, hash, memo, cluster, signature, payer, anchored_at
             from forecast_anchors where weekend_id = $1",
            &[&weekend_id],
        )
        .await?
        .map(|r| Anchor {
            scheme: r.get(0),
            hash: r.get(1),
            memo: r.get(2),
            cluster: r.get(3),
            signature: r.get(4),
            payer: r.get(5),
            anchored_at: r.get(6),
        }))
}

/// Records a sent memo. A second anchor for the same weekend is ignored.
pub async fn insert_anchor(client: &Client, weekend_id: i32, a: &Anchor) -> Result<u64> {
    Ok(client
        .execute(
            "insert into forecast_anchors (weekend_id, scheme, hash, memo, cluster, signature, payer)
             values ($1, $2, $3, $4, $5, $6, $7)
             on conflict (weekend_id) do nothing",
            &[
                &weekend_id,
                &a.scheme,
                &a.hash,
                &a.memo,
                &a.cluster,
                &a.signature,
                &a.payer,
            ],
        )
        .await?)
}

/// Holdout skill and direction for Signal backtest rows, for the thread's
/// caveat line: (n, skill, hits, directional).
pub async fn holdout_signal(
    client: &Client,
    holdout_from: NaiveDate,
    live_from: NaiveDate,
) -> Result<(i64, Option<Decimal>, i64, i64)> {
    let r = client
        .query_one(
            "select count(*),
                    1 - sum(r.abs_error) / nullif(sum(r.naive_abs_error), 0),
                    count(*) filter (where r.hit),
                    count(r.hit)
             from results r
             join forecasts f on f.id = r.forecast_id
             join weekends w on w.id = f.weekend_id
             where f.kind = 'backtest' and f.label = 'signal'
               and w.friday_date >= $1 and w.friday_date < $2",
            &[&holdout_from, &live_from],
        )
        .await?;
    Ok((r.get(0), r.get(1), r.get(2), r.get(3)))
}
