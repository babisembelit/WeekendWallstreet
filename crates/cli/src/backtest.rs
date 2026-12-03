//! `wws backtest fetch | run` and `wws replay`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use chrono::{Days, NaiveDate, NaiveTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde_json::json;
use wws_core::calendar;
use wws_core::gap::{ScoreRule, Summary};
use wws_core::price::{CandleField, PoolWeighting, PriceRule};
use wws_core::trust::TrustFloors;
use wws_core::weekend::{self, CutoffRule, WeekendWindow};
use wws_db::market::{self, BacktestRow, BacktestScore, PoolRef, WeekendRow};
use wws_db::Client;

use crate::data::{self, FetchStats, LAUNCH};
use crate::engine::{self, Outcome, Params, Report, Row};

/// Every Q-10 to Q-12 choice and trust floor, as command-line flags.
#[derive(Debug, Clone, clap::Args)]
pub struct ParamArgs {
    /// Sunday cutoff, New York time (Q-10).
    #[arg(long, default_value = "20:00")]
    pub cutoff: NaiveTime,
    /// Price inside the candles (Q-11): `last-close` or `vwap:<hours>`.
    #[arg(long, default_value = "last-close")]
    pub price: String,
    /// Combining pools (Q-11): `deepest`, `volume` or `median`.
    #[arg(long, default_value = "volume")]
    pub pools: String,
    /// A pool with no candle for this many hours gives no price.
    #[arg(long, default_value_t = 6)]
    pub stale_hours: i64,
    /// |g| below this has no direction (Q-12).
    #[arg(long, default_value = "0.001")]
    pub near_zero: Decimal,
    /// Trust floor: weekend volume in USD across pools.
    #[arg(long, default_value = "10000")]
    pub min_volume: Decimal,
    /// Trust floor: hours with at least one swap, close to cutoff.
    #[arg(long, default_value_t = 12)]
    pub min_hours: usize,
    /// Trust ceiling: largest disagreement between pools.
    #[arg(long, default_value = "0.02")]
    pub max_dispersion: Decimal,
    /// Trust ceiling: age of the price used, in hours.
    #[arg(long, default_value_t = 3)]
    pub max_stale_hours: i64,
    /// Deepest pools per stock (plus the oldest pool).
    #[arg(long, default_value_t = 3)]
    pub max_pools: usize,
    /// Only these token symbols (e.g. NVDAX TSLAX). Default: every in-scope stock.
    #[arg(long, num_args = 1..)]
    pub symbols: Vec<String>,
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
                max_dispersion: self.max_dispersion,
                max_staleness: TimeDelta::hours(self.max_stale_hours),
                ..TrustFloors::default()
            },
        })
    }

    fn as_json(&self) -> serde_json::Value {
        json!({
            "cutoff_et": self.cutoff.to_string(), "price": self.price, "pools": self.pools,
            "stale_hours": self.stale_hours, "near_zero": self.near_zero,
            "min_volume": self.min_volume, "min_hours": self.min_hours,
            "max_dispersion": self.max_dispersion, "max_stale_hours": self.max_stale_hours,
            "max_pools": self.max_pools,
        })
    }
}

async fn chosen_pools(client: &Client, a: &ParamArgs) -> Result<Vec<PoolRef>> {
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

fn today_ny() -> NaiveDate {
    Utc::now()
        .with_timezone(&chrono_tz::America::New_York)
        .date_naive()
}

/// `wws backtest fetch`: bring candles and bars up to date, incrementally.
pub async fn fetch(client: &Client, a: &ParamArgs) -> Result<FetchStats> {
    let pools = chosen_pools(client, a).await?;
    let cg = wws_ingest::coingecko::CoinGecko::new(
        &std::env::var("COINGECKO_API_KEY").context("COINGECKO_API_KEY is not set")?,
    )?;
    let massive = wws_ingest::massive::Massive::new(
        &std::env::var("MASSIVE_API_KEY").context("MASSIVE_API_KEY is not set")?,
    )?;
    let mut stats = FetchStats::default();
    eprintln!("fetching candles for {} pools", pools.len());
    data::fetch_candles(client, &cg, &pools, Utc::now(), &mut stats).await?;

    let mut stocks: Vec<(i32, String)> = pools
        .iter()
        .map(|p| (p.stock_id, p.ticker.clone()))
        .collect();
    stocks.dedup();
    let until = today_ny().pred_opt().unwrap();
    eprintln!(
        "fetching daily bars for {} tickers (Massive: about 13 s each)",
        stocks.len()
    );
    data::fetch_bars(client, &massive, &stocks, until, &mut stats).await?;
    Ok(stats)
}

/// Completed weekends since launch: the next open has passed.
fn completed_weekends(cutoff: CutoffRule) -> Result<Vec<WeekendWindow>> {
    let now = Utc::now();
    let all = weekend::weekends_between(LAUNCH + Days::new(1), today_ny(), cutoff)?;
    Ok(all.into_iter().filter(|w| w.next_open_at < now).collect())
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
    let span = crate::fixture::span_for(first, last, p);
    let stocks = data::load_stocks(
        client,
        pools,
        span.from,
        span.to,
        span.bars_from,
        span.bars_to,
    )
    .await?;
    let mut out = Vec::new();
    for w in weekends {
        out.extend(engine::run_weekend(w, &stocks, p));
    }
    Ok(out)
}

/// `wws backtest run`.
pub async fn run(
    client: &mut Client,
    a: &ParamArgs,
    write: bool,
    json_out: Option<PathBuf>,
) -> Result<Report> {
    let p = a.to_params()?;
    let pools = chosen_pools(client, a).await?;
    let weekends = completed_weekends(p.cutoff)?;
    eprintln!(
        "{} weekends ({} to {}), {} pools",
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

    if write {
        let (f, r) = write_backtest(client, &weekends, &outcomes, a).await?;
        eprintln!("wrote {f} backtest forecasts and {r} results");
    }
    let path = json_out.unwrap_or_else(|| {
        PathBuf::from(format!(
            "reports/backtest/run-{}.json",
            Utc::now().format("%Y%m%dT%H%M%SZ")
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
            "generated_at": Utc::now(), "params": a.as_json(), "report": report, "rows": rows,
        }))?,
    )?;
    eprintln!("report written to {}", path.display());
    Ok(report)
}

fn compact(r: &Row) -> serde_json::Value {
    json!({
        "weekend": r.weekend, "symbol": r.symbol, "label": r.trust.label,
        "failed": r.trust.failed, "implied_gap": r.forecast.implied_gap,
        "actual_gap": r.score.map(|s| s.actual_gap), "hit": r.score.and_then(|s| s.hit),
        "weekend_volume_usd": r.trust_inputs.weekend_volume_usd.round_dp(0),
        "active_hours": r.trust_inputs.active_hours,
    })
}

async fn write_backtest(
    client: &mut Client,
    weekends: &[WeekendWindow],
    outcomes: &[Outcome],
    a: &ParamArgs,
) -> Result<(u64, u64)> {
    let wrows: Vec<WeekendRow> = weekends
        .iter()
        .map(|w| WeekendRow {
            friday_date: w.id.0,
            friday_close_at: w.last_close_at,
            cutoff_at: w.cutoff_at,
            monday_session: w.next_session,
            monday_open_at: w.next_open_at,
        })
        .collect();
    let params = a.as_json();
    let rows: Vec<BacktestRow> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Forecast(r) => Some(r),
            Outcome::Skipped { .. } => None,
        })
        .map(|r| BacktestRow {
            friday_date: r.weekend,
            stock_id: r.stock_id,
            c_f: r.forecast.c_f,
            t_f: r.forecast.t_f,
            t_s: r.forecast.t_s,
            implied_gap: r.forecast.implied_gap,
            label: r.trust.label.as_str(),
            trust: json!({"inputs": r.trust_inputs, "result": r.trust}),
            inputs: json!({"params": params, "at_close": r.price_at_close,
                           "at_cutoff": r.price_at_cutoff}),
            raw_ids: r.raw_ids.clone(),
            score: match (r.score, r.open_bar_id) {
                (Some(s), Some(bar)) => Some(BacktestScore {
                    open_bar_id: bar,
                    actual_open: s.actual_open,
                    actual_gap: s.actual_gap,
                    hit: s.hit,
                    abs_error: s.abs_error,
                    naive_abs_error: s.naive_abs_error,
                }),
                _ => None,
            },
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

pub fn print_report(r: &Report) {
    let pct =
        |d: Option<Decimal>| d.map_or("-".into(), |x| format!("{:.1}%", x * Decimal::from(100)));
    let line = |name: &str, s: &Summary| {
        println!(
            "  {name:<10} n={:<5} direction {:>6} of {:<5} skill {:>7}   MAE {:>6}  naive {:>6}",
            s.n,
            pct(s.direction_accuracy),
            s.n_direction,
            s.skill.map_or("-".into(), |x| format!("{:.3}", x)),
            pct(s.mae),
            pct(s.naive_mae),
        )
    };
    println!(
        "{} weekends, {} forecasts, {} scored",
        r.weekends, r.forecasts, r.scored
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
    let pct = |d: Decimal| format!("{:+.2}%", d * Decimal::from(100));
    println!(
        "{:<8} {:<7} {:>10} {:>10} {:>10} {:>8} {:>10} {:>10} {:>8}  hit",
        "symbol", "label", "C_F", "T_F", "T_S", "ĝ", "implied", "open", "g"
    );
    for o in outcomes {
        match o {
            Outcome::Forecast(r) => {
                let f = &r.forecast;
                println!(
                    "{:<8} {:<7} {:>10.2} {:>10.2} {:>10.2} {:>8} {:>10.2} {:>10} {:>8}  {}",
                    r.symbol,
                    r.trust.label.as_str(),
                    f.c_f,
                    f.t_f,
                    f.t_s,
                    pct(f.implied_gap),
                    f.implied_open,
                    r.score
                        .map_or("-".into(), |s| format!("{:.2}", s.actual_open)),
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

/// `wws backtest record-fixture`: fetch one weekend live into a fixture file.
pub async fn record_fixture(
    client: &Client,
    a: &ParamArgs,
    weekend: NaiveDate,
    out: &std::path::Path,
) -> Result<usize> {
    let p = a.to_params()?;
    let w = window_for(weekend, p.cutoff)?;
    let pools = chosen_pools(client, a).await?;
    let cg = wws_ingest::coingecko::CoinGecko::new(
        &std::env::var("COINGECKO_API_KEY").context("COINGECKO_API_KEY is not set")?,
    )?;
    let massive = wws_ingest::massive::Massive::new(
        &std::env::var("MASSIVE_API_KEY").context("MASSIVE_API_KEY is not set")?,
    )?;
    crate::fixture::record(&pools, &w, &p, &cg, &massive, out).await
}
