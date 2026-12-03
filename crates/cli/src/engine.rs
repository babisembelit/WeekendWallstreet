//! The forecast engine: one weekend, many stocks, no I/O.
//!
//! For each stock: C_F from the last session's bar, T_F and T_S from its pools'
//! hourly candles at the close and at the cutoff, the trust gates over the
//! weekend so far, then the score against the next session's open if known.
//! Every number keeps the raw_responses ids behind it (N-1).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{NaiveDate, TimeDelta};
use rust_decimal::Decimal;
use serde::Serialize;
use wws_core::gap::{self, Forecast, Score, ScoreRule, Summary};
use wws_core::price::{self, Candle, PoolCandles, PricePoint, PriceRule};
use wws_core::trust::{self, TrustFloors, TrustInputs, TrustLabel, TrustResult};
use wws_core::weekend::{CutoffRule, WeekendWindow};

#[derive(Debug, Clone, Default)]
pub struct Params {
    pub cutoff: CutoffRule,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub id: i64,
    pub open: Decimal,
    pub close: Decimal,
    pub raw_id: i64,
}

/// Everything the engine knows about one stock. Pools deepest first.
#[derive(Debug, Clone)]
pub struct StockData {
    pub stock_id: i32,
    pub symbol: String,
    pub ticker: String,
    pub pools: Vec<PoolSeries>,
    pub bars: BTreeMap<NaiveDate, Bar>,
    /// Live only; None in the backtest.
    pub reserve_usd: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// The equities API has no bar for the last session.
    NoFridayClose,
    /// No pool had a fresh enough price at the close.
    NoTokenPriceAtClose,
    /// No pool had a fresh enough price at the cutoff.
    NoTokenPriceAtCutoff,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub weekend: NaiveDate,
    pub stock_id: i32,
    pub symbol: String,
    pub forecast: Forecast,
    pub trust_inputs: TrustInputs,
    pub trust: TrustResult,
    pub price_at_close: PricePoint,
    pub price_at_cutoff: PricePoint,
    /// None until the next session's bar exists.
    pub score: Option<Score>,
    #[serde(skip)]
    pub open_bar_id: Option<i64>,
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
    let Some(friday) = s.bars.get(&w.last_session) else {
        return skip(Skip::NoFridayClose);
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
    let Some(forecast) = gap::forecast(friday.close, at_close.price, at_cutoff.price) else {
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
    };
    let trust = trust::assess(&trust_inputs, &p.floors);

    let monday = s.bars.get(&w.next_session);
    let score = monday.and_then(|b| gap::score(&forecast, b.open, &p.score));

    let mut raw: BTreeSet<i64> = BTreeSet::new();
    raw.insert(friday.raw_id);
    if let Some(b) = monday {
        raw.insert(b.raw_id);
    }
    for pp in [&at_close, &at_cutoff] {
        raw.extend(candle_raw_ids(s, pp, p));
    }

    Outcome::Forecast(Box::new(Row {
        weekend: w.id.0,
        stock_id: s.stock_id,
        symbol: s.symbol.clone(),
        forecast,
        trust_inputs,
        trust,
        price_at_close: at_close,
        price_at_cutoff: at_cutoff,
        score,
        open_bar_id: monday.map(|b| b.id),
        raw_ids: raw.into_iter().collect(),
    }))
}

/// Raw ids of the candles a price used: the last one ending at or before the
/// instant in each contributing pool (and the VWAP window's, if any).
fn candle_raw_ids(s: &StockData, pp: &PricePoint, p: &Params) -> Vec<i64> {
    let window = match p.price.field {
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
    pub skipped: BTreeMap<String, usize>,
    pub overall: Summary,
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
        skipped,
        overall: summarize(&|_| true),
        by_label,
        signal_by_stock,
        all_by_stock,
        gate_failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use rust_decimal_macros::dec;
    use wws_core::weekend::WeekendWindow;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// Flat candles every hour from `from` for `hours`, all at `price` except
    /// that the price steps to `later` from `step_at` on.
    fn series(
        from: DateTime<Utc>,
        hours: i64,
        price: Decimal,
        later: Decimal,
        step_at: DateTime<Utc>,
    ) -> PoolSeries {
        let mut candles = Vec::new();
        let mut raw_ids = Vec::new();
        for h in 0..hours {
            let at = from + TimeDelta::hours(h);
            let p = if at >= step_at { later } else { price };
            candles.push(Candle {
                at,
                open: p,
                high: p,
                low: p,
                close: p,
                volume_usd: dec!(5000),
            });
            raw_ids.push(1000 + h / 24); // one raw page per day
        }
        PoolSeries {
            address: "pool".into(),
            candles,
            raw_ids,
        }
    }

    fn stock(w: &WeekendWindow, monday_open: Option<Decimal>) -> StockData {
        let start = w.last_close_at - TimeDelta::hours(24);
        let mut bars = BTreeMap::new();
        bars.insert(
            w.last_session,
            Bar {
                id: 1,
                open: dec!(99),
                close: dec!(100),
                raw_id: 7,
            },
        );
        if let Some(o) = monday_open {
            bars.insert(
                w.next_session,
                Bar {
                    id: 2,
                    open: o,
                    close: o,
                    raw_id: 8,
                },
            );
        }
        StockData {
            stock_id: 1,
            symbol: "TESTX".into(),
            ticker: "TEST".into(),
            // Token at 101 (1% premium) through Friday, 103.02 from Saturday noon UTC.
            pools: vec![series(
                start,
                100,
                dec!(101),
                dec!(103.02),
                w.last_close_at + TimeDelta::hours(20),
            )],
            bars,
            reserve_usd: None,
        }
    }

    #[test]
    fn forecasts_and_scores_one_stock() {
        let w = WeekendWindow::for_saturday(d(2026, 12, 5), CutoffRule::default()).unwrap();
        let out = run_weekend(&w, &[stock(&w, Some(dec!(101.5)))], &Params::default());
        let Outcome::Forecast(r) = &out[0] else {
            panic!("{out:?}")
        };
        // ĝ = 103.02 / 101 − 1 = 2%; the 1% premium doesn't count.
        assert_eq!(r.forecast.implied_gap, dec!(0.02));
        assert_eq!(r.forecast.implied_open, dec!(102.00));
        let s = r.score.unwrap();
        assert_eq!(s.actual_gap, dec!(0.015));
        assert_eq!(s.hit, Some(true));
        assert_eq!(r.trust.label, TrustLabel::Signal);
        assert!(r.raw_ids.contains(&7) && r.raw_ids.contains(&8));
        assert!(
            r.raw_ids.iter().any(|id| *id >= 1000),
            "candle raw ids kept"
        );
        assert_eq!(r.open_bar_id, Some(2));
    }

    #[test]
    fn unscored_without_monday_bar_and_skips_are_explained() {
        let w = WeekendWindow::for_saturday(d(2026, 12, 5), CutoffRule::default()).unwrap();
        let s = stock(&w, None);
        let out = run_weekend(&w, std::slice::from_ref(&s), &Params::default());
        let Outcome::Forecast(r) = &out[0] else {
            panic!()
        };
        assert!(r.score.is_none());

        let mut no_friday = s.clone();
        no_friday.bars.clear();
        let mut no_candles = s;
        no_candles.pools[0].candles.clear();
        no_candles.pools[0].raw_ids.clear();
        let out = run_weekend(&w, &[no_friday, no_candles], &Params::default());
        let reasons: Vec<_> = out
            .iter()
            .map(|o| match o {
                Outcome::Skipped { reason, .. } => *reason,
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            reasons,
            vec![Skip::NoFridayClose, Skip::NoTokenPriceAtClose]
        );

        let rep = report(1, &out);
        assert_eq!(rep.forecasts, 0);
        assert_eq!(rep.skipped["NoFridayClose"], 1);
    }
}
