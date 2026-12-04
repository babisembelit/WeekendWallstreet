//! `wws backtest sweep`: many parameter variants over the tuning period, from
//! stored candles, in one comparison table. For choosing Q-10, Q-11, Q-12,
//! Q-24 and the trust floors. It never touches the holdout.

use std::path::PathBuf;

use anyhow::{bail, Result};
use chrono::{NaiveTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::json;
use wws_core::gap::Summary;
use wws_core::split::Period;

use crate::backtest::{self, ParamArgs};
use crate::data;
use crate::engine::{self, Outcome};

/// Values to try. Every flag takes a comma-separated list; the sweep runs
/// every combination. Flags not listed here (stale hours, pools per stock,
/// symbols) come from the usual parameter flags.
#[derive(Debug, Clone, clap::Args)]
pub struct SweepArgs {
    #[arg(long, value_delimiter = ',', default_value = "18:00,20:00")]
    pub cutoffs: Vec<NaiveTime>,
    #[arg(long, value_delimiter = ',', default_value = "11:00")]
    pub t_ms: Vec<NaiveTime>,
    #[arg(long, value_delimiter = ',', default_value = "last-close,vwap:3")]
    pub prices: Vec<String>,
    #[arg(
        long = "pool-weightings",
        value_delimiter = ',',
        default_value = "volume,deepest,median"
    )]
    pub weightings: Vec<String>,
    #[arg(long, value_delimiter = ',', default_value = "0.001")]
    pub near_zeros: Vec<Decimal>,
    #[arg(long, value_delimiter = ',', default_value = "5000,10000,25000")]
    pub min_volumes: Vec<Decimal>,
    #[arg(long, value_delimiter = ',', default_value = "6,12")]
    pub min_hours_list: Vec<usize>,
    #[arg(long, value_delimiter = ',', default_value = "0.02")]
    pub max_dispersions: Vec<Decimal>,
    #[arg(long, value_delimiter = ',', default_value = "3")]
    pub max_stale_hours_list: Vec<i64>,
    #[arg(long, value_delimiter = ',', default_value = "0.5")]
    pub max_moves: Vec<Decimal>,
    /// Refuse grids larger than this.
    #[arg(long, default_value_t = 400)]
    pub max_variants: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SweepRow {
    pub params: ParamArgs,
    pub forecasts: usize,
    pub scored: usize,
    pub signal: Summary,
    pub overall: Summary,
}

fn variants(base: &ParamArgs, s: &SweepArgs) -> Vec<ParamArgs> {
    let mut out = Vec::new();
    for &cutoff in &s.cutoffs {
        for &t_m in &s.t_ms {
            for price in &s.prices {
                for pools in &s.weightings {
                    for &near_zero in &s.near_zeros {
                        for &min_volume in &s.min_volumes {
                            for &min_hours in &s.min_hours_list {
                                for &max_dispersion in &s.max_dispersions {
                                    for &max_stale_hours in &s.max_stale_hours_list {
                                        for &max_move in &s.max_moves {
                                            out.push(ParamArgs {
                                                cutoff,
                                                t_m,
                                                price: price.clone(),
                                                pools: pools.clone(),
                                                near_zero,
                                                min_volume,
                                                min_hours,
                                                max_dispersion,
                                                max_stale_hours,
                                                max_move,
                                                ..base.clone()
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// Runs every variant over the tuning weekends. Candles are loaded once.
pub async fn sweep(
    client: &wws_db::Client,
    base: &ParamArgs,
    s: &SweepArgs,
    json_out: Option<PathBuf>,
) -> Result<Vec<SweepRow>> {
    let vs = variants(base, s);
    if vs.len() > s.max_variants {
        bail!(
            "{} variants is more than --max-variants {}; narrow the lists",
            vs.len(),
            s.max_variants
        );
    }
    for v in &vs {
        v.to_params()?; // reject a bad value before loading anything
    }

    // One load covering every variant: earliest start, latest T_M.
    let mut from = None;
    let mut to = None;
    for v in &vs {
        let p = v.to_params()?;
        let ws = backtest::completed_weekends(&p, Period::Tuning)?;
        let (Some(first), Some(last)) = (ws.first(), ws.last()) else {
            continue;
        };
        let span = crate::fixture::span_for(first, last, &p)?;
        let lead = match p.price.field {
            wws_core::price::CandleField::Vwap { window } => window,
            _ => TimeDelta::zero(),
        };
        let f = span.from - lead;
        from = Some(from.map_or(f, |x: chrono::DateTime<Utc>| x.min(f)));
        to = Some(to.map_or(span.to, |x: chrono::DateTime<Utc>| x.max(span.to)));
    }
    let (Some(from), Some(to)) = (from, to) else {
        bail!("no completed tuning weekends");
    };
    let pools = backtest::chosen_pools(client, base).await?;
    eprintln!(
        "{} variants over the tuning period; loading candles for {} pools ({from} to {to})",
        vs.len(),
        pools.len()
    );
    let stocks = data::load_stocks(client, &pools, from, to).await?;
    eprintln!(
        "loaded {} candles",
        stocks
            .iter()
            .flat_map(|s| &s.pools)
            .map(|p| p.candles.len())
            .sum::<usize>()
    );

    let mut rows = Vec::new();
    for (i, v) in vs.iter().enumerate() {
        let p = v.to_params()?;
        let ws = backtest::completed_weekends(&p, Period::Tuning)?;
        let mut outcomes: Vec<Outcome> = Vec::new();
        for w in &ws {
            outcomes.extend(engine::run_weekend(w, &stocks, &p));
        }
        let r = engine::report(ws.len(), &outcomes);
        rows.push(SweepRow {
            params: v.clone(),
            forecasts: r.forecasts,
            scored: r.scored,
            signal: r
                .by_label
                .get("signal")
                .cloned()
                .unwrap_or_else(|| wws_core::gap::summarize(std::iter::empty())),
            overall: r.overall,
        });
        if (i + 1) % 20 == 0 {
            eprintln!("  {}/{} variants", i + 1, vs.len());
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.signal.skill));

    let path = json_out.unwrap_or_else(|| {
        PathBuf::from(format!(
            "reports/backtest/sweep-tuning-{}.json",
            Utc::now().format("%Y%m%dT%H%M%SZ")
        ))
    });
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "generated_at": Utc::now(), "period": "tuning", "rows": rows,
        }))?,
    )?;
    eprintln!("sweep written to {}", path.display());
    Ok(rows)
}

pub fn print_sweep(rows: &[SweepRow], top: usize) {
    let pct = |d: Option<Decimal>| {
        d.map_or("-".into(), |x| {
            format!("{:.1}%", (x * Decimal::from(100)).round_dp(1))
        })
    };
    let sk = |d: Option<Decimal>| d.map_or("-".into(), |x| format!("{:+.3}", x.round_dp(3)));
    println!(
        "{:>5} {:>5} {:<10} {:<7} {:>6} {:>6} {:>3} {:>5} {:>3} | {:>5} {:>5} | {:>5} {:>7} {:>6} | {:>7} {:>6}",
        "cut", "T_M", "price", "pools", "zero", "minvol", "hrs", "disp", "stl",
        "fcst", "score", "sig n", "sig skl", "sig dir", "all skl", "all dir"
    );
    for r in rows.iter().take(top) {
        let a = &r.params;
        println!(
            "{:>5} {:>5} {:<10} {:<7} {:>6} {:>6} {:>3} {:>5} {:>3} | {:>5} {:>5} | {:>5} {:>7} {:>6} | {:>7} {:>6}",
            a.cutoff.format("%H:%M").to_string(),
            a.t_m.format("%H:%M").to_string(),
            a.price,
            a.pools,
            a.near_zero,
            a.min_volume,
            a.min_hours,
            a.max_dispersion,
            a.max_stale_hours,
            r.forecasts,
            r.scored,
            r.signal.n,
            sk(r.signal.skill),
            pct(r.signal.direction_accuracy),
            sk(r.overall.skill),
            pct(r.overall.direction_accuracy),
        );
    }
    if rows.len() > top {
        println!("({} more in the JSON report)", rows.len() - top);
    }
    println!(
        "Tuning period only (in sample). The best row out of many is flattered by \
         chance: prefer settings that do well across neighbours, not one lucky peak."
    );
}
