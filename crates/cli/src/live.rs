//! `wws forecast` and `wws score`: the live weekend.
//!
//! `forecast` runs at the Sunday cutoff. It waits until the cutoff hour's
//! candle has closed, fetches the weekend's candles and each pool's depth,
//! applies the trust gates and freezes the forecasts (N-1). `score` runs after
//! T_M (11:00 am ET Monday by default): it reads T_M from the pools' candles
//! and scores every frozen forecast against its stored T_F. Both are safe to
//! re-run: a published weekend is never written again, a scored forecast is
//! never scored again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};
use chrono::{Datelike, Days, NaiveDate, TimeDelta, Utc, Weekday};
use rust_decimal::Decimal;
use serde_json::json;
use wws_core::gap::{self, Forecast};
use wws_core::weekend::WeekendWindow;
use wws_db::live::{self, LiveResult, LiveRow, PointSnapshot, Published};
use wws_db::market::{self, PoolRef, WeekendRow};
use wws_db::Client;
use wws_ingest::PgSink;

use crate::backtest::{self, ParamArgs};
use crate::data::{self, FetchStats};
use crate::engine::{self, Outcome, Params};

/// How long after an hour ends before its candle is treated as final.
const SETTLE: TimeDelta = TimeDelta::minutes(10);
/// The longest `forecast` will wait for the cutoff (scheduled runs start early).
const MAX_WAIT: TimeDelta = TimeDelta::hours(2);

#[derive(Debug, Clone)]
pub struct ForecastOptions {
    /// Last session before the weekend; default: the current weekend.
    pub weekend: Option<NaiveDate>,
    /// Parameters file (as written by `backtest run --save-params`); default:
    /// the parameter flags.
    pub params_file: Option<PathBuf>,
    /// Compute and print, write nothing.
    pub dry_run: bool,
}

/// Parameters from `file` if given (keeping `--symbols` from the flags), else the flags.
pub fn load_params(flags: &ParamArgs, file: &Option<PathBuf>) -> Result<ParamArgs> {
    let Some(path) = file else {
        return Ok(flags.clone());
    };
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut a: ParamArgs =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    a.symbols = flags.symbols.clone();
    Ok(a)
}

/// The code version behind a run: GITHUB_SHA in Actions, else the local HEAD.
fn code_version() -> Option<String> {
    std::env::var("GITHUB_SHA").ok().or_else(|| {
        let out = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    })
}

/// The weekend containing today (New York), or the one just ended if today is
/// a weekday: the most recent Saturday on or before today.
pub fn current_weekend(today: NaiveDate, p: &Params) -> Result<WeekendWindow> {
    let back =
        (today.weekday().num_days_from_monday() + 7 - Weekday::Sat.num_days_from_monday()) % 7;
    let saturday = today - Days::new(u64::from(back));
    Ok(WeekendWindow::for_saturday(saturday, p.cutoff)?)
}

fn weekend_row(w: &WeekendWindow, p: &Params) -> Result<WeekendRow> {
    Ok(WeekendRow {
        friday_date: w.id.0,
        friday_close_at: w.last_close_at,
        cutoff_at: w.cutoff_at,
        monday_session: w.next_session,
        monday_open_at: w.next_open_at,
        t_m_at: w.t_m_at(p.t_m)?,
    })
}

#[derive(Debug, Default)]
pub struct ForecastSummary {
    pub weekend: Option<NaiveDate>,
    pub fetch: FetchStats,
    pub outcomes: Vec<Outcome>,
    pub published: Option<Published>,
}

/// `wws forecast`.
pub async fn forecast(
    client: &mut Client,
    flags: &ParamArgs,
    o: &ForecastOptions,
) -> Result<ForecastSummary> {
    let a = load_params(flags, &o.params_file)?;
    let p = a.to_params()?;
    let w = match o.weekend {
        Some(d) => backtest::window_for(d, p.cutoff)?,
        None => current_weekend(backtest::today_ny(), &p)?,
    };
    let ready_at = w.cutoff_at + SETTLE;
    let now = Utc::now();
    let past = now >= w.next_open_at;
    if !o.dry_run {
        if past {
            // A late backup run after an earlier run froze the weekend: nothing to do.
            if let Some(lw) = live::live_weekend(client, w.id.0).await? {
                return Ok(ForecastSummary {
                    weekend: Some(w.id.0),
                    fetch: FetchStats::default(),
                    outcomes: Vec::new(),
                    published: Some(Published::Already {
                        forecasts: lw.rows.len() as i64,
                    }),
                });
            }
            bail!(
                "the {} weekend's Monday open has passed; a live forecast can't be published \
                 after it (N-1). Use --dry-run to look at it",
                w.id.0
            );
        }
        if now < ready_at {
            let wait = ready_at - now;
            if wait > MAX_WAIT {
                bail!(
                    "too early: the cutoff is {} (waits at most {} h)",
                    w.cutoff_at,
                    MAX_WAIT.num_hours()
                );
            }
            eprintln!(
                "waiting {} min for the cutoff candle to close ({})",
                wait.num_minutes() + 1,
                ready_at
            );
            tokio::time::sleep(wait.to_std()?).await;
        }
    } else if now < ready_at {
        eprintln!("note: before the cutoff; T_S uses the latest candle so far");
    }

    let pools = backtest::chosen_pools(client, &a).await?;
    let cg = backtest::coingecko()?;
    let span = crate::fixture::span_for(&w, &w, &p)?;
    let mut fetch = FetchStats::default();
    eprintln!(
        "{} weekend: fetching candles for {} pools",
        w.id.0,
        pools.len()
    );
    data::fetch_candles(client, &cg, &pools, Utc::now(), Some(span.from), &mut fetch).await?;

    // Depth now (live only: reserves can't be read for the past).
    let mut reserve: BTreeMap<i32, Decimal> = BTreeMap::new();
    let mut depth_raw: BTreeMap<i32, Vec<i64>> = BTreeMap::new();
    if !past {
        eprintln!("reading depth for {} pools", pools.len());
        let sink = PgSink(client);
        let mut snaps = Vec::new();
        for pr in &pools {
            match cg.pool_snapshot(&sink, &pr.address).await {
                Ok(snap) => {
                    if let Some(r) = snap.reserve_usd {
                        *reserve.entry(pr.stock_id).or_default() += r;
                    }
                    depth_raw.entry(pr.stock_id).or_default().push(snap.raw_id);
                    snaps.push(PointSnapshot {
                        pool_id: pr.id,
                        at: Utc::now(),
                        reserve_usd: snap.reserve_usd,
                        raw_id: snap.raw_id,
                    });
                }
                Err(e) => fetch
                    .failures
                    .push(format!("{} depth {}: {e}", pr.symbol, pr.address)),
            }
        }
        if !o.dry_run {
            live::insert_point_snapshots(client, &snaps).await?;
        }
    }

    // Candles that start before the cutoff: nothing after it can leak in.
    let mut stocks = data::load_stocks(client, &pools, span.from, w.cutoff_at).await?;
    for s in &mut stocks {
        s.reserve_usd = if past {
            None
        } else {
            Some(reserve.get(&s.stock_id).copied().unwrap_or_default())
        };
    }
    let outcomes = engine::run_weekend(&w, &stocks, &p);

    let params = serde_json::to_value(&a)?;
    let version = code_version();
    let pool_ids: BTreeMap<i32, Vec<i32>> = pools.iter().fold(BTreeMap::new(), |mut m, pr| {
        m.entry(pr.stock_id).or_insert_with(Vec::new).push(pr.id);
        m
    });
    let rows: Vec<LiveRow> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Forecast(r) => Some(r),
            Outcome::Skipped { .. } => None,
        })
        .map(|r| {
            let mut raw: BTreeSet<i64> = r.raw_ids.iter().copied().collect();
            raw.extend(depth_raw.get(&r.stock_id).into_iter().flatten());
            LiveRow {
                stock_id: r.stock_id,
                t_f: r.forecast.t_f,
                t_s: r.forecast.t_s,
                implied_gap: r.forecast.implied_gap,
                label: r.trust.label.as_str(),
                trust: json!({"inputs": r.trust_inputs, "result": r.trust}),
                inputs: json!({
                    "params": params,
                    "params_file": o.params_file.as_ref().map(|f| f.display().to_string()),
                    "code_version": version,
                    "pool_ids": pool_ids.get(&r.stock_id),
                    "at_close": r.price_at_close,
                    "at_cutoff": r.price_at_cutoff,
                }),
                raw_ids: raw.into_iter().collect(),
            }
        })
        .collect();

    let published = if o.dry_run {
        None
    } else {
        Some(live::publish_live(client, &weekend_row(&w, &p)?, &rows).await?)
    };
    Ok(ForecastSummary {
        weekend: Some(w.id.0),
        fetch,
        outcomes,
        published,
    })
}

#[derive(Debug, Clone)]
pub struct ScoreOptions {
    pub dry_run: bool,
}

#[derive(Debug, Default)]
pub struct ScoreSummary {
    pub weekends: Vec<NaiveDate>,
    pub fetch: FetchStats,
    /// (symbol, result); None when no pool traded in the T_M window.
    pub scored: Vec<(String, NaiveDate, Option<LiveResult>)>,
    pub written: u64,
}

/// `wws score`: every frozen live forecast whose T_M time has passed.
pub async fn score(client: &mut Client, o: &ScoreOptions) -> Result<ScoreSummary> {
    let pending = live::pending_live(client, Utc::now() - SETTLE).await?;
    let mut summary = ScoreSummary::default();
    if pending.is_empty() {
        return Ok(summary);
    }
    let mut by_weekend: BTreeMap<NaiveDate, Vec<live::PendingForecast>> = BTreeMap::new();
    for f in pending {
        by_weekend.entry(f.friday_date).or_default().push(f);
    }
    let all_pools = market::in_scope_pools(client).await?;
    let cg = backtest::coingecko()?;

    for (friday, forecasts) in by_weekend {
        summary.weekends.push(friday);
        // The parameters frozen with the forecast, not today's flags.
        let a: ParamArgs = serde_json::from_value(forecasts[0].inputs["params"].clone())
            .context("reading the frozen forecast's parameters")?;
        let p = a.to_params()?;
        let w = backtest::window_for(friday, p.cutoff)?;
        let t_m_at = w.t_m_at(p.t_m)?;
        let wanted: BTreeSet<i32> = forecasts.iter().flat_map(|f| pool_ids(&f.inputs)).collect();
        let pools: Vec<PoolRef> = all_pools
            .iter()
            .filter(|pr| wanted.contains(&pr.id))
            .cloned()
            .collect();
        let from = w.next_open_at - TimeDelta::hours(2);
        eprintln!(
            "{friday} weekend: fetching candles for {} pools to read T_M at {t_m_at}",
            pools.len()
        );
        data::fetch_candles(
            client,
            &cg,
            &pools,
            Utc::now(),
            Some(from),
            &mut summary.fetch,
        )
        .await?;
        let stocks = data::load_stocks(client, &pools, from, t_m_at).await?;

        let window = format!(
            "close of the 1h candle ending {} ET",
            p.t_m.at.format("%H:%M")
        );
        let mut rows = Vec::new();
        for f in &forecasts {
            let Some(s) = stocks.iter().find(|s| s.stock_id == f.stock_id) else {
                summary
                    .scored
                    .push((format!("stock {}", f.stock_id), friday, None));
                continue;
            };
            let frozen = Forecast {
                t_f: f.t_f,
                t_s: f.t_s,
                implied_gap: f.implied_gap,
            };
            let res = engine::t_m_price(&w, s, &p).and_then(|(pp, ids)| {
                gap::score(&frozen, pp.price, &p.score).map(|sc| LiveResult {
                    forecast_id: f.forecast_id,
                    t_m: sc.t_m,
                    t_m_window: window.clone(),
                    actual_gap: sc.actual_gap,
                    hit: sc.hit,
                    abs_error: sc.abs_error,
                    naive_abs_error: sc.naive_abs_error,
                    raw_ids: ids,
                })
            });
            if let Some(r) = &res {
                rows.push(r.clone());
            }
            summary.scored.push((s.symbol.clone(), friday, res));
        }
        if !o.dry_run {
            summary.written += live::insert_live_results(client, friday, &rows).await?;
        }
    }
    Ok(summary)
}

fn pool_ids(inputs: &serde_json::Value) -> Vec<i32> {
    inputs["pool_ids"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_i64())
                .map(|x| x as i32)
                .collect()
        })
        .unwrap_or_default()
}

pub fn print_forecast(s: &ForecastSummary) {
    let pct = |d: Decimal| format!("{:+.2}%", (d * Decimal::from(100)).round_dp(2));
    println!(
        "{:<8} {:<7} {:>10} {:>10} {:>8}  failed gates",
        "symbol", "label", "T_F", "T_S", "ĝ"
    );
    let (mut n, mut signal, mut skipped) = (0, 0, 0);
    for o in &s.outcomes {
        match o {
            Outcome::Forecast(r) => {
                n += 1;
                signal += usize::from(r.trust.label.as_str() == "signal");
                println!(
                    "{:<8} {:<7} {:>10.2} {:>10.2} {:>8}  {:?}",
                    r.symbol,
                    r.trust.label.as_str(),
                    r.forecast.t_f.round_dp(2),
                    r.forecast.t_s.round_dp(2),
                    pct(r.forecast.implied_gap),
                    r.trust.failed
                );
            }
            Outcome::Skipped { .. } => skipped += 1,
        }
    }
    println!(
        "{} weekend: {n} forecasts ({signal} signal), {skipped} stocks skipped (no token price)",
        s.weekend.map(|d| d.to_string()).unwrap_or_default()
    );
    println!(
        "candles added: {}, fetch failures: {}",
        s.fetch.candles_added,
        s.fetch.failures.len()
    );
    for f in &s.fetch.failures {
        println!("  failed: {f}");
    }
    match &s.published {
        Some(Published::Now { forecasts }) => {
            println!("published and frozen: {forecasts} forecasts")
        }
        Some(Published::Already { forecasts }) => {
            println!("already published earlier ({forecasts} forecasts); nothing written")
        }
        None => println!("dry run: nothing written"),
    }
}

pub fn print_score(s: &ScoreSummary, dry_run: bool) {
    if s.weekends.is_empty() {
        println!("nothing to score: no frozen forecast has reached its T_M time");
        return;
    }
    let pct = |d: Decimal| format!("{:+.2}%", (d * Decimal::from(100)).round_dp(2));
    println!(
        "{:<8} {:<11} {:>10} {:>8} {:>8}  hit",
        "symbol", "weekend", "T_M", "g", "|ĝ−g|"
    );
    let mut missing = 0;
    for (sym, friday, r) in &s.scored {
        match r {
            Some(r) => println!(
                "{:<8} {:<11} {:>10.2} {:>8} {:>8}  {}",
                sym,
                friday,
                r.t_m.round_dp(2),
                pct(r.actual_gap),
                pct(r.abs_error),
                r.hit.map_or("-", |h| if h { "yes" } else { "no" })
            ),
            None => {
                missing += 1;
                println!("{sym:<8} {friday:<11} no trade in the T_M candle: not scored");
            }
        }
    }
    println!(
        "{} scored, {missing} without T_M; {}",
        s.scored.len() - missing,
        if dry_run {
            "dry run: nothing written".to_string()
        } else {
            format!("{} results written", s.written)
        }
    );
    for f in &s.fetch.failures {
        println!("  failed: {f}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_weekend_is_the_latest_saturday() {
        let p = Params::default();
        let d = |m, dd| NaiveDate::from_ymd_opt(2026, m, dd).unwrap();
        // Sun 6 Dec and Mon 7 Dec both belong to the weekend of Fri 4 Dec.
        assert_eq!(current_weekend(d(12, 6), &p).unwrap().id.0, d(12, 4));
        assert_eq!(current_weekend(d(12, 7), &p).unwrap().id.0, d(12, 4));
        assert_eq!(current_weekend(d(12, 5), &p).unwrap().id.0, d(12, 4));
        assert_eq!(current_weekend(d(12, 13), &p).unwrap().id.0, d(12, 11));
    }

    #[test]
    fn pool_ids_from_inputs() {
        assert_eq!(pool_ids(&json!({"pool_ids": [3, 7]})), vec![3, 7]);
        assert!(pool_ids(&json!({})).is_empty());
    }
}
