//! The forecast engine: one weekend, many stocks, no I/O.
//!
//! For each stock: T_F and T_S from its pools' hourly candles at Friday's close
//! and at the Sunday cutoff, the trust gates over the weekend so far, then the
//! score against T_M, the token's price after Monday's open, if known. Only
//! CoinGecko pool data goes in; no equity price (N-9). Every number keeps the
//! raw_responses ids behind it (N-1).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use wws_core::gap::{self, Forecast, Score, ScoreRule, Summary};
use wws_core::price::{self, Candle, CandleField, PoolCandles, PricePoint, PriceRule};
use wws_core::split::{self, Period};
use wws_core::trust::{self, TrustFloors, TrustInputs, TrustLabel, TrustResult};
use wws_core::weekend::{CutoffRule, TmRule, WeekendWindow};

#[derive(Debug, Clone, Default)]
pub struct Params {
    pub cutoff: CutoffRule,
    pub t_m: TmRule,
    pub price: PriceRule,
    pub score: ScoreRule,
    pub floors: TrustFloors,
}

/// One pool's candles (oldest first) with the raw response id of each.
#[derive(Debug, Clone)]
pub struct PoolSeries {
    pub address: String,
    pub candles: Vec<Candle>,
    pub raw_ids: Vec<i64>,
}

/// Everything the engine knows about one stock. Pools deepest first.
#[derive(Debug, Clone)]
pub struct StockData {
    pub stock_id: i32,
    pub symbol: String,
    pub pools: Vec<PoolSeries>,
    /// Live only; None in the backtest.
    pub reserve_usd: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// No pool had a fresh enough price at the close.
    NoTokenPriceAtClose,
    /// No pool had a fresh enough price at the cutoff.
    NoTokenPriceAtCutoff,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub weekend: NaiveDate,
    pub period: Period,
    pub stock_id: i32,
    pub symbol: String,
    pub forecast: Forecast,
    pub trust_inputs: TrustInputs,
    pub trust: TrustResult,
    pub price_at_close: PricePoint,
    pub price_at_cutoff: PricePoint,
    pub t_m_at: DateTime<Utc>,
    /// None until a pool has a candle that starts after the open and ends at
    /// or before `t_m_at`.
    pub price_at_t_m: Option<PricePoint>,
    pub score: Option<Score>,
    pub raw_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub enum Outcome {
    Forecast(Box<Row>),
    Skipped {
        weekend: NaiveDate,
        symbol: String,
        reason: Skip,
    },
}

pub fn run_weekend(w: &WeekendWindow, stocks: &[StockData], p: &Params) -> Vec<Outcome> {
    stocks.iter().map(|s| run_stock(w, s, p)).collect()
}

fn run_stock(w: &WeekendWindow, s: &StockData, p: &Params) -> Outcome {
    let skip = |reason| Outcome::Skipped {
        weekend: w.id.0,
        symbol: s.symbol.clone(),
        reason,
    };
    let pools: Vec<PoolCandles<'_>> = s
        .pools
        .iter()
        .map(|ps| PoolCandles {
            pool: &ps.address,
            candles: &ps.candles,
        })
        .collect();
    let Some(at_close) = price::price_at(&pools, w.last_close_at, &p.price) else {
        return skip(Skip::NoTokenPriceAtClose);
    };
    let Some(at_cutoff) = price::price_at(&pools, w.cutoff_at, &p.price) else {
        return skip(Skip::NoTokenPriceAtCutoff);
    };
    let Some(forecast) = gap::forecast(at_close.price, at_cutoff.price) else {
        return skip(Skip::NoTokenPriceAtClose);
    };

    let staleness = |pp: &PricePoint| {
        pp.pools
            .iter()
            .map(|x| x.staleness)
            .max()
            .unwrap_or(TimeDelta::zero())
    };
    let trust_inputs = TrustInputs {
        weekend_volume_usd: price::volume_between(&pools, w.last_close_at, w.cutoff_at),
        active_hours: price::active_hours_between(&pools, w.last_close_at, w.cutoff_at),
        reserve_usd: s.reserve_usd,
        dispersion_at_close: at_close.dispersion,
        dispersion_at_cutoff: at_cutoff.dispersion,
        staleness_at_close: staleness(&at_close),
        staleness_at_cutoff: staleness(&at_cutoff),
        implied_gap: forecast.implied_gap,
    };
    let trust = trust::assess(&trust_inputs, &p.floors);

    let t_m_at = w.t_m_at(p.t_m).expect("next session is a calendar session");
    let t_m = t_m_price(w, s, p);
    let score = t_m
        .as_ref()
        .and_then(|(pp, _)| gap::score(&forecast, pp.price, &p.score));

    let mut raw: BTreeSet<i64> = BTreeSet::new();
    for pp in [&at_close, &at_cutoff] {
        raw.extend(candle_raw_ids(s, pp, &p.price));
    }
    let at_t_m = t_m.map(|(pp, ids)| {
        raw.extend(ids);
        pp
    });

    Outcome::Forecast(Box::new(Row {
        weekend: w.id.0,
        period: split::period_of(w.id.0),
        stock_id: s.stock_id,
        symbol: s.symbol.clone(),
        forecast,
        trust_inputs,
        trust,
        price_at_close: at_close,
        price_at_cutoff: at_cutoff,
        t_m_at,
        price_at_t_m: at_t_m,
        score,
        raw_ids: raw.into_iter().collect(),
    }))
}

/// T_M and the raw ids behind it: only a candle that starts at or after the
/// open and ends by `t_m_at` counts, so no pre-open weekend trade can stand in
/// for the re-pegged price. None when no pool traded in that window.
pub fn t_m_price(w: &WeekendWindow, s: &StockData, p: &Params) -> Option<(PricePoint, Vec<i64>)> {
    let t_m_at = w.t_m_at(p.t_m).ok()?;
    let rule = PriceRule {
        field: CandleField::LastClose,
        max_staleness: (t_m_at - w.next_open_at - TimeDelta::hours(1)).max(TimeDelta::zero()),
        ..p.price
    };
    let pools: Vec<PoolCandles<'_>> = s
        .pools
        .iter()
        .map(|ps| PoolCandles {
            pool: &ps.address,
            candles: &ps.candles,
        })
        .collect();
    let pp = price::price_at(&pools, t_m_at, &rule)?;
    let ids = candle_raw_ids(s, &pp, &rule);
    Some((pp, ids))
}

/// Raw ids of the candles a price used: the last one ending at or before the
/// instant in each contributing pool (and the VWAP window's, if any).
pub fn candle_raw_ids(s: &StockData, pp: &PricePoint, rule: &PriceRule) -> Vec<i64> {
    let window = match rule.field {
        price::CandleField::LastClose => TimeDelta::hours(1),
        price::CandleField::Vwap { window } => window,
    };
    let mut out = Vec::new();
    for used in &pp.pools {
        let Some(ps) = s.pools.iter().find(|x| x.address == used.pool) else {
            continue;
        };
        let end = pp.at - used.staleness;
        for (c, id) in ps.candles.iter().zip(&ps.raw_ids) {
            if c.end() <= end && c.end() > end - window {
                out.push(*id);
            }
        }
    }
    out
}

/// What a backtest run says, overall and per stock.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub weekends: usize,
    pub forecasts: usize,
    pub scored: usize,
    /// Forecasts with no T_M (no pool traded in the T_M candle).
    pub unscored: usize,
    pub skipped: BTreeMap<String, usize>,
    pub overall: Summary,
    pub by_period: BTreeMap<String, Summary>,
    pub by_label: BTreeMap<String, Summary>,
    /// Per stock, Signal-labelled weekends only.
    pub signal_by_stock: BTreeMap<String, Summary>,
    /// Per stock, all weekends.
    pub all_by_stock: BTreeMap<String, Summary>,
    /// Which gates fail how often.
    pub gate_failures: BTreeMap<String, usize>,
}

pub fn report(weekends: usize, outcomes: &[Outcome]) -> Report {
    let mut skipped = BTreeMap::new();
    let mut gate_failures = BTreeMap::new();
    let mut rows = Vec::new();
    for o in outcomes {
        match o {
            Outcome::Forecast(r) => {
                for g in &r.trust.failed {
                    *gate_failures.entry(format!("{g:?}")).or_insert(0) += 1;
                }
                rows.push(r.as_ref());
            }
            Outcome::Skipped { reason, .. } => {
                *skipped.entry(format!("{reason:?}")).or_insert(0) += 1;
            }
        }
    }
    let scored: Vec<&Row> = rows.iter().copied().filter(|r| r.score.is_some()).collect();
    let summarize = |f: &dyn Fn(&Row) -> bool| {
        gap::summarize(
            scored
                .iter()
                .filter(|r| f(r))
                .filter_map(|r| r.score.as_ref()),
        )
    };
    let mut by_period = BTreeMap::new();
    for period in [Period::Tuning, Period::Holdout, Period::Live] {
        let s = summarize(&|r| r.period == period);
        if s.n > 0 {
            by_period.insert(period.as_str().to_string(), s);
        }
    }
    let mut by_label = BTreeMap::new();
    for label in [TrustLabel::Signal, TrustLabel::Mixed, TrustLabel::Noise] {
        let s = summarize(&|r| r.trust.label == label);
        if s.n > 0 {
            by_label.insert(label.as_str().to_string(), s);
        }
    }
    let symbols: BTreeSet<&str> = scored.iter().map(|r| r.symbol.as_str()).collect();
    let mut signal_by_stock = BTreeMap::new();
    let mut all_by_stock = BTreeMap::new();
    for sym in symbols {
        let all = summarize(&|r| r.symbol == sym);
        all_by_stock.insert(sym.to_string(), all);
        let sig = summarize(&|r| r.symbol == sym && r.trust.label == TrustLabel::Signal);
        if sig.n > 0 {
            signal_by_stock.insert(sym.to_string(), sig);
        }
    }
    Report {
        weekends,
        forecasts: rows.len(),
        scored: scored.len(),
        unscored: rows.len() - scored.len(),
        skipped,
        overall: summarize(&|_| true),
        by_period,
        by_label,
        signal_by_stock,
        all_by_stock,
        gate_failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use wws_core::weekend::WeekendWindow;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// Hourly candles from `from` for `hours`. The price is `fri` until
    /// `step_at`, then `sun`, then `mon` from `mon_at` on. One raw page per day.
    fn series(from: DateTime<Utc>, hours: i64, steps: &[(DateTime<Utc>, Decimal)]) -> PoolSeries {
        let mut candles = Vec::new();
        let mut raw_ids = Vec::new();
        for h in 0..hours {
            let at = from + TimeDelta::hours(h);
            let p = steps.iter().rev().find(|(t, _)| at >= *t).unwrap().1;
            candles.push(Candle {
                at,
                open: p,
                high: p,
                low: p,
                close: p,
                volume_usd: dec!(5000),
            });
            raw_ids.push(1000 + h / 24);
        }
        PoolSeries {
            address: "pool".into(),
            candles,
            raw_ids,
        }
    }

    fn stock(w: &WeekendWindow, through_monday: bool) -> StockData {
        let start = w.last_close_at - TimeDelta::hours(24);
        let end = if through_monday {
            w.next_open_at + TimeDelta::hours(4)
        } else {
            w.cutoff_at + TimeDelta::hours(1)
        };
        StockData {
            stock_id: 1,
            symbol: "TESTX".into(),
            // 101 through Friday, 103.02 from Saturday, 102.515 from the open.
            pools: vec![series(
                start,
                (end - start).num_hours(),
                &[
                    (start, dec!(101)),
                    (w.last_close_at + TimeDelta::hours(20), dec!(103.02)),
                    (w.next_open_at, dec!(102.515)),
                ],
            )],
            reserve_usd: None,
        }
    }

    #[test]
    fn forecasts_and_scores_one_stock_on_t_m() {
        let w = WeekendWindow::for_saturday(d(2026, 12, 5), CutoffRule::default()).unwrap();
        let out = run_weekend(&w, &[stock(&w, true)], &Params::default());
        let Outcome::Forecast(r) = &out[0] else {
            panic!("{out:?}")
        };
        assert_eq!(r.period, Period::Live);
        // ĝ = 103.02 / 101 − 1 = 2%.
        assert_eq!(r.forecast.implied_gap, dec!(0.02));
        // T_M is the 10:00–11:00 ET candle's close (16:00 UTC in December).
        let tm = r.price_at_t_m.as_ref().unwrap();
        assert_eq!(tm.price, dec!(102.515));
        assert_eq!(tm.pools[0].staleness, TimeDelta::zero());
        let s = r.score.unwrap();
        assert_eq!(s.actual_gap, dec!(0.015)); // 102.515 / 101 − 1
        assert_eq!(s.hit, Some(true));
        assert_eq!(r.trust.label, TrustLabel::Signal);
        assert!(
            r.raw_ids.iter().all(|id| *id >= 1000),
            "candle raw ids only"
        );
    }

    #[test]
    fn pre_open_trades_never_give_t_m() {
        let w = WeekendWindow::for_saturday(d(2026, 12, 5), CutoffRule::default()).unwrap();
        let mut s = stock(&w, true);
        // Drop every candle from the open on: the last trade is before 9:30 ET.
        let keep = s.pools[0]
            .candles
            .iter()
            .take_while(|c| c.at < w.next_open_at - TimeDelta::hours(1))
            .count();
        s.pools[0].candles.truncate(keep);
        s.pools[0].raw_ids.truncate(keep);
        let out = run_weekend(&w, &[s], &Params::default());
        let Outcome::Forecast(r) = &out[0] else {
            panic!()
        };
        assert!(r.price_at_t_m.is_none());
        assert!(r.score.is_none());
    }

    #[test]
    fn unscored_without_monday_candles_and_skips_are_explained() {
        let w = WeekendWindow::for_saturday(d(2026, 12, 5), CutoffRule::default()).unwrap();
        let s = stock(&w, false);
        let out = run_weekend(&w, std::slice::from_ref(&s), &Params::default());
        let Outcome::Forecast(r) = &out[0] else {
            panic!()
        };
        assert!(r.score.is_none());
        let rep = report(1, &out);
        assert_eq!((rep.forecasts, rep.scored, rep.unscored), (1, 0, 1));

        let mut no_candles = s;
        no_candles.pools[0].candles.clear();
        no_candles.pools[0].raw_ids.clear();
        let out = run_weekend(&w, &[no_candles], &Params::default());
        assert!(matches!(
            out[0],
            Outcome::Skipped {
                reason: Skip::NoTokenPriceAtClose,
                ..
            }
        ));
        assert_eq!(report(1, &out).skipped["NoTokenPriceAtClose"], 1);
    }
}
