//! `wws backtest fetch | run | record-fixture` and `wws replay`.
//!
//! The backtest is split by period (TDD: Backtest and replay). `run --period
//! tuning` is for choosing floors, Q-11 and Q-12, with any flags. `run --period
//! holdout` gives the headline numbers: it takes its parameters only from a
//! committed parameters file, records that file's commit, and runs once.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use chrono::{Days, NaiveDate, NaiveTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use wws_core::calendar;
use wws_core::gap::{ScoreRule, Summary};
use wws_core::price::{CandleField, PoolWeighting, PriceRule};
use wws_core::split::{self, Period};
use wws_core::trust::TrustFloors;
use wws_core::weekend::{self, CutoffRule, TmRule, WeekendWindow};
use wws_db::market::{self, BacktestRow, BacktestScore, PoolRef, WeekendRow};
use wws_db::Client;

use crate::data::{self, FetchStats, LAUNCH};
use crate::engine::{self, Outcome, Params, Report, Row};

/// Every Q-10 to Q-12 and Q-24 choice and trust floor, as command-line flags.
/// The same fields make up the committed parameters file for the holdout.
/// The defaults are the tuned values in `params/backtest.json`, so a run with
/// no flags matches the published numbers (a test keeps them in step).
#[derive(Debug, Clone, PartialEq, clap::Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamArgs {
    /// Sunday cutoff, New York time (Q-10).
    #[arg(long, default_value = "20:00")]
    pub cutoff: NaiveTime,
    /// When T_M is read on the next session, New York time (Q-24). Only a
    /// candle that starts after the 9:30 open and ends by then counts.
    #[arg(long, default_value = "11:00")]
    pub t_m: NaiveTime,
    /// Price inside the candles (Q-11): `last-close` or `vwap:<hours>`.
    #[arg(long, default_value = "vwap:3")]
    pub price: String,
    /// Combining pools (Q-11): `deepest`, `volume` or `median`.
    #[arg(long, default_value = "volume")]
    pub pools: String,
    /// A pool with no candle for this many hours gives no price.
    #[arg(long, default_value_t = 6)]
    pub stale_hours: i64,
    /// |g| below this has no direction (Q-12).
    #[arg(long, default_value = "0.0025")]
    pub near_zero: Decimal,
    /// Trust floor: weekend volume in USD across pools.
    #[arg(long, default_value = "25000")]
    pub min_volume: Decimal,
    /// Trust floor: hours with at least one swap, close to cutoff.
    #[arg(long, default_value_t = 12)]
    pub min_hours: usize,
    /// Trust floor, live only: the chosen pools' combined reserves in USD when
    /// the forecast is made. The backtest can't check it (no past depth).
    #[arg(long, default_value = "50000")]
    #[serde(default = "default_min_reserve")]
    pub min_reserve: Decimal,
    /// Trust ceiling: largest disagreement between pools.
    #[arg(long, default_value = "0.02")]
    pub max_dispersion: Decimal,
    /// Trust ceiling: age of the price used, in hours.
    #[arg(long, default_value_t = 3)]
    pub max_stale_hours: i64,
    /// Data-sanity cap: |implied gap| above this is a broken candle (Noise).
    #[arg(long, default_value = "0.5")]
    #[serde(default = "default_max_move")]
    pub max_move: Decimal,
    /// Deepest pools per stock (plus the oldest pool).
    #[arg(long, default_value_t = 3)]
    pub max_pools: usize,
    /// Only these token symbols (e.g. NVDAX TSLAX). Default: every in-scope
    /// stock. Not allowed for the holdout.
    #[arg(long, num_args = 1..)]
    #[serde(skip)]
    pub symbols: Vec<String>,
}

fn default_min_reserve() -> Decimal {
    Decimal::from(50_000)
}

fn default_max_move() -> Decimal {
    Decimal::new(5, 1)
}

impl ParamArgs {
    pub fn to_params(&self) -> Result<Params> {
        let field = match self.price.as_str() {
            "last-close" => CandleField::LastClose,
            s if s.starts_with("vwap:") => CandleField::Vwap {
                window: TimeDelta::hours(s[5..].parse().context("vwap:<hours>")?),
            },
            other => bail!("--price {other}: use last-close or vwap:<hours>"),
        };
        let weighting = match self.pools.as_str() {
            "deepest" => PoolWeighting::Deepest,
            "volume" => PoolWeighting::VolumeWeighted,
            "median" => PoolWeighting::Median,
            other => bail!("--pools {other}: use deepest, volume or median"),
        };
        Ok(Params {
            cutoff: CutoffRule {
                sunday_time: self.cutoff,
            },
            t_m: TmRule { at: self.t_m },
            price: PriceRule {
                field,
                weighting,
                max_staleness: TimeDelta::hours(self.stale_hours),
                ..PriceRule::default()
            },
            score: ScoreRule {
                near_zero: self.near_zero,
            },
            floors: TrustFloors {
                min_weekend_volume_usd: self.min_volume,
                min_active_hours: self.min_hours,
                min_reserve_usd: self.min_reserve,
                max_dispersion: self.max_dispersion,
                max_staleness: TimeDelta::hours(self.max_stale_hours),
                max_move: self.max_move,
            },
        })
    }

    fn as_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("params serialize")
    }
}

pub(crate) async fn chosen_pools(client: &Client, a: &ParamArgs) -> Result<Vec<PoolRef>> {
    let all = market::in_scope_pools(client).await?;
    let wanted: BTreeSet<String> = a.symbols.iter().map(|s| s.to_uppercase()).collect();
    let all: Vec<PoolRef> = all
        .into_iter()
        .filter(|p| wanted.is_empty() || wanted.contains(&p.symbol.to_uppercase()))
        .collect();
    if all.is_empty() {
        bail!("no in-scope pools match; run `wws seed-registry` first?");
    }
    Ok(data::select_pools(&all, a.max_pools))
}

pub(crate) fn today_ny() -> NaiveDate {
    Utc::now()
        .with_timezone(&chrono_tz::America::New_York)
        .date_naive()
}

pub(crate) fn coingecko() -> Result<wws_ingest::coingecko::CoinGecko> {
    Ok(wws_ingest::coingecko::CoinGecko::new(
        &std::env::var("COINGECKO_API_KEY").context("COINGECKO_API_KEY is not set")?,
    )?)
}

/// `wws backtest fetch`: bring pool candles up to date, incrementally. Only
/// CoinGecko is called; T_F, T_S and T_M all come from these candles.
pub async fn fetch(client: &Client, a: &ParamArgs) -> Result<FetchStats> {
    let pools = chosen_pools(client, a).await?;
    let cg = coingecko()?;
    let mut stats = FetchStats::default();
    eprintln!("fetching candles for {} pools", pools.len());
    data::fetch_candles(client, &cg, &pools, Utc::now(), None, &mut stats).await?;
    Ok(stats)
}

/// Weekends since launch in `period` whose T_M time has passed.
pub(crate) fn completed_weekends(p: &Params, period: Period) -> Result<Vec<WeekendWindow>> {
    let now = Utc::now();
    let all = weekend::weekends_between(LAUNCH + Days::new(1), today_ny(), p.cutoff)?;
    let mut out = Vec::new();
    for w in all {
        if split::period_of(w.id.0) == period
            && !split::is_excluded(w.id.0)
            && w.t_m_at(p.t_m)? < now
        {
            out.push(w);
        }
    }
    Ok(out)
}

/// Runs the engine over `weekends` from stored data.
async fn run_from_store(
    client: &Client,
    pools: &[PoolRef],
    weekends: &[WeekendWindow],
    p: &Params,
) -> Result<Vec<Outcome>> {
    let (Some(first), Some(last)) = (weekends.first(), weekends.last()) else {
        return Ok(Vec::new());
    };
    let span = crate::fixture::span_for(first, last, p)?;
    let stocks = data::load_stocks(client, pools, span.from, span.to).await?;
    let mut out = Vec::new();
    for w in weekends {
        out.extend(engine::run_weekend(w, &stocks, p));
    }
    Ok(out)
}

/// The commit that last changed `file`, if it is tracked and has no
/// uncommitted changes. The holdout runs only on committed parameters.
fn committed_params(file: &Path) -> Result<String> {
    let git = |args: &[&str]| -> Result<String> {
        let out = Command::new("git")
            .args(args)
            .output()
            .context("running git")?;
        if !out.status.success() {
            bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let f = file.to_str().context("parameters path is not UTF-8")?;
    git(&["ls-files", "--error-unmatch", f])
        .with_context(|| format!("{f} is not committed; commit it before the holdout"))?;
    if !git(&["status", "--porcelain", "--", f])?.is_empty() {
        bail!("{f} has uncommitted changes; commit them before the holdout");
    }
    git(&["log", "-1", "--format=%H", "--", f])
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub period: Period,
    /// Holdout only: the committed parameters file.
    pub params_file: PathBuf,
    /// Tuning only: write the flags used to this parameters file.
    pub save_params: Option<PathBuf>,
    /// Holdout only: why it is being run again (kept in the report).
    pub rerun_reason: Option<String>,
    pub write: bool,
    pub json_out: Option<PathBuf>,
}

/// `wws backtest run`.
pub async fn run(client: &mut Client, flags: &ParamArgs, o: &RunOptions) -> Result<Report> {
    let (a, params_commit) = match o.period {
        Period::Tuning => {
            if let Some(path) = &o.save_params {
                std::fs::write(path, serde_json::to_string_pretty(flags)? + "\n")?;
                eprintln!(
                    "parameters written to {}; commit them before the holdout",
                    path.display()
                );
            }
            (flags.clone(), None)
        }
        Period::Holdout => {
            if !flags.symbols.is_empty() {
                bail!("the holdout runs on every in-scope stock; drop --symbols");
            }
            let commit = committed_params(&o.params_file)?;
            let text = std::fs::read_to_string(&o.params_file)?;
            let a: ParamArgs = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", o.params_file.display()))?;
            if a != *flags && *flags != default_flags() {
                eprintln!(
                    "note: the holdout uses {} only; parameter flags are ignored",
                    o.params_file.display()
                );
            }
            let previous = holdout_reports()?;
            if !previous.is_empty() && o.rerun_reason.is_none() {
                bail!(
                    "the holdout has already been run ({}). It is run once; to run it again, \
                     give --rerun-reason and publish the earlier result next to the new one",
                    previous.join(", ")
                );
            }
            (a, Some(commit))
        }
        Period::Live => bail!("live weekends are forecast and scored by `forecast` and `score`"),
    };

    let p = a.to_params()?;
    let pools = chosen_pools(client, &a).await?;
    let weekends = completed_weekends(&p, o.period)?;
    eprintln!(
        "{} period: {} weekends ({} to {}), {} pools",
        o.period.as_str(),
        weekends.len(),
        weekends
            .first()
            .map(|w| w.id.0.to_string())
            .unwrap_or_default(),
        weekends
            .last()
            .map(|w| w.id.0.to_string())
            .unwrap_or_default(),
        pools.len()
    );
    let outcomes = run_from_store(client, &pools, &weekends, &p).await?;
    let report = engine::report(weekends.len(), &outcomes);

    if o.write {
        let (f, r) = write_backtest(client, &weekends, &outcomes, &a, &p, &params_commit).await?;
        eprintln!("wrote {f} backtest forecasts and {r} results");
    }
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    let path = o.json_out.clone().unwrap_or_else(|| {
        PathBuf::from(format!(
            "reports/backtest/{}-{stamp}.json",
            o.period.as_str()
        ))
    });
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let rows: Vec<_> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Forecast(r) => Some(compact(r)),
            Outcome::Skipped { .. } => None,
        })
        .collect();
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "generated_at": Utc::now(),
            "period": o.period.as_str(),
            "params": a.as_json(),
            "params_file": (o.period == Period::Holdout).then(|| o.params_file.display().to_string()),
            "params_commit": params_commit,
            "rerun_reason": o.rerun_reason,
            "report": report,
            "rows": rows,
        }))?,
    )?;
    eprintln!("report written to {}", path.display());
    Ok(report)
}

fn default_flags() -> ParamArgs {
    use clap::Parser;
    #[derive(Parser)]
    struct P {
        #[command(flatten)]
        a: ParamArgs,
    }
    P::parse_from(["x"]).a
}

/// Earlier holdout reports in reports/backtest/.
fn holdout_reports() -> Result<Vec<String>> {
    let dir = Path::new("reports/backtest");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let name = e?.file_name().to_string_lossy().to_string();
        if name.starts_with("holdout-") {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

fn compact(r: &Row) -> serde_json::Value {
    json!({
        "weekend": r.weekend, "period": r.period, "symbol": r.symbol, "label": r.trust.label,
        "failed": r.trust.failed, "implied_gap": r.forecast.implied_gap,
        "actual_gap": r.score.map(|s| s.actual_gap), "hit": r.score.and_then(|s| s.hit),
        "weekend_volume_usd": r.trust_inputs.weekend_volume_usd.round_dp(0),
        "active_hours": r.trust_inputs.active_hours,
    })
}

fn t_m_window(p: &Params) -> String {
    format!(
        "close of the 1h candle ending {} ET",
        p.t_m.at.format("%H:%M")
    )
}

async fn write_backtest(
    client: &mut Client,
    weekends: &[WeekendWindow],
    outcomes: &[Outcome],
    a: &ParamArgs,
    p: &Params,
    params_commit: &Option<String>,
) -> Result<(u64, u64)> {
    let wrows = weekends
        .iter()
        .map(|w| {
            Ok(WeekendRow {
                friday_date: w.id.0,
                friday_close_at: w.last_close_at,
                cutoff_at: w.cutoff_at,
                monday_session: w.next_session,
                monday_open_at: w.next_open_at,
                t_m_at: w.t_m_at(p.t_m)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let params = a.as_json();
    let window = t_m_window(p);
    let rows: Vec<BacktestRow> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Forecast(r) => Some(r),
            Outcome::Skipped { .. } => None,
        })
        .map(|r| BacktestRow {
            friday_date: r.weekend,
            stock_id: r.stock_id,
            t_f: r.forecast.t_f,
            t_s: r.forecast.t_s,
            implied_gap: r.forecast.implied_gap,
            label: r.trust.label.as_str(),
            trust: json!({"inputs": r.trust_inputs, "result": r.trust}),
            inputs: json!({"period": r.period, "params": params, "params_commit": params_commit,
                           "at_close": r.price_at_close, "at_cutoff": r.price_at_cutoff,
                           "at_t_m": r.price_at_t_m}),
            raw_ids: r.raw_ids.clone(),
            score: r.score.map(|s| BacktestScore {
                t_m: s.t_m,
                t_m_window: window.clone(),
                actual_gap: s.actual_gap,
                hit: s.hit,
                abs_error: s.abs_error,
                naive_abs_error: s.naive_abs_error,
            }),
        })
        .collect();
    Ok(market::replace_backtest(client, &wrows, &rows).await?)
}

/// The weekend whose last session is `weekend`.
pub fn window_for(weekend: NaiveDate, cutoff: CutoffRule) -> Result<WeekendWindow> {
    calendar::next_session(weekend).context("weekend date out of calendar range")?;
    let mut saturday = weekend + Days::new(1);
    while chrono::Datelike::weekday(&saturday) != chrono::Weekday::Sat {
        saturday = saturday + Days::new(1);
    }
    let w = WeekendWindow::for_saturday(saturday, cutoff)?;
    if w.id.0 != weekend {
        bail!(
            "{weekend} is not the last session before a weekend; that weekend is {}",
            w.id.0
        );
    }
    Ok(w)
}

/// `wws replay --weekend <last session date>`: one weekend from stored data.
pub async fn replay(client: &Client, a: &ParamArgs, weekend: NaiveDate) -> Result<Vec<Outcome>> {
    let p = a.to_params()?;
    let w = window_for(weekend, p.cutoff)?;
    let pools = chosen_pools(client, a).await?;
    run_from_store(client, &pools, &[w], &p).await
}

/// `wws backtest record-fixture`: fetch one weekend's candles live into a
/// fixture file. Nothing is written to Neon.
pub async fn record_fixture(
    client: &Client,
    a: &ParamArgs,
    weekend: NaiveDate,
    out: &Path,
) -> Result<usize> {
    let p = a.to_params()?;
    let w = window_for(weekend, p.cutoff)?;
    let pools = chosen_pools(client, a).await?;
    crate::fixture::record(&pools, &w, &p, &coingecko()?, out).await
}

pub fn print_report(r: &Report) {
    let pct = |d: Option<Decimal>| {
        d.map_or("-".into(), |x| {
            format!("{:.1}%", (x * Decimal::from(100)).round_dp(1))
        })
    };
    let line = |name: &str, s: &Summary| {
        println!(
            "  {name:<10} n={:<5} direction {:>6} of {:<5} skill {:>7}   MAE {:>6}  naive {:>6}",
            s.n,
            pct(s.direction_accuracy),
            s.n_direction,
            s.skill
                .map_or("-".into(), |x| format!("{:.3}", x.round_dp(3))),
            pct(s.mae),
            pct(s.naive_mae),
        )
    };
    println!(
        "{} weekends, {} forecasts, {} scored, {} with no T_M",
        r.weekends, r.forecasts, r.scored, r.unscored
    );
    println!("skipped: {:?}", r.skipped);
    println!("gate failures: {:?}", r.gate_failures);
    line("overall", &r.overall);
    for (label, s) in &r.by_label {
        line(label, s);
    }
    println!("signal weekends by stock (n >= 5), best skill first:");
    let mut v: Vec<_> = r.signal_by_stock.iter().filter(|(_, s)| s.n >= 5).collect();
    v.sort_by_key(|(_, s)| std::cmp::Reverse(s.skill));
    for (sym, s) in v {
        line(sym, s);
    }
}

pub fn print_replay(outcomes: &[Outcome]) {
    let pct = |d: Decimal| format!("{:+.2}%", (d * Decimal::from(100)).round_dp(2));
    println!(
        "{:<8} {:<7} {:<8} {:>10} {:>10} {:>8} {:>10} {:>8}  hit",
        "symbol", "label", "period", "T_F", "T_S", "ĝ", "T_M", "g"
    );
    for o in outcomes {
        match o {
            Outcome::Forecast(r) => {
                let f = &r.forecast;
                println!(
                    "{:<8} {:<7} {:<8} {:>10.2} {:>10.2} {:>8} {:>10} {:>8}  {}",
                    r.symbol,
                    r.trust.label.as_str(),
                    r.period.as_str(),
                    f.t_f.round_dp(2),
                    f.t_s.round_dp(2),
                    pct(f.implied_gap),
                    r.score
                        .map_or("-".into(), |s| format!("{:.2}", s.t_m.round_dp(2))),
                    r.score.map_or("-".into(), |s| pct(s.actual_gap)),
                    r.score
                        .and_then(|s| s.hit)
                        .map_or("-", |h| if h { "yes" } else { "no" }),
                );
            }
            Outcome::Skipped { symbol, reason, .. } => println!("{symbol:<8} skipped: {reason:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run with no flags must match the committed, published parameters.
    #[test]
    fn defaults_are_the_committed_params() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../params/backtest.json");
        let text = std::fs::read_to_string(path).unwrap();
        let committed: ParamArgs = serde_json::from_str(&text).unwrap();
        assert_eq!(default_flags(), committed);
    }

    #[test]
    fn decimals_round_when_printed() {
        let x = Decimal::from(230) / Decimal::from(376);
        let s = format!("{:.1}%", (x * Decimal::from(100)).round_dp(1));
        assert_eq!(s, "61.2%");
    }
}
