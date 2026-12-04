//! Trust gates that label each forecast (TDD: Trust score).
//!
//! A stock is Noise if weekend volume or activity is under a floor, pool depth
//! is under a floor, its pools disagree by more than a ceiling, or the implied
//! gap is too large to be a real weekend move (a broken candle). The floors
//! here are placeholders: the backtest sets them and the methodology page
//! publishes them.

use chrono::TimeDelta;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Matches the `forecasts.label` check in migration 0001.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLabel {
    Signal,
    /// Passes the gates but has a weak track record (needs hit rates, P-10).
    Mixed,
    Noise,
}

impl TrustLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            TrustLabel::Signal => "signal",
            TrustLabel::Mixed => "mixed",
            TrustLabel::Noise => "noise",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// Weekend volume across pools.
    Volume,
    /// Hours with at least one swap between the close and the cutoff.
    ActiveHours,
    /// Pool reserves (only known live: OHLCV has no historical depth).
    Depth,
    /// Pools disagree on the price, at the close or at the cutoff.
    Disagreement,
    /// The price used at the close or the cutoff is older than allowed.
    Staleness,
    /// |implied gap| is above the data-sanity cap: a broken candle, not a move.
    MaxMove,
}

/// What the gates look at for one stock and weekend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustInputs {
    pub weekend_volume_usd: Decimal,
    pub active_hours: usize,
    /// None in the backtest: reserves can't be fetched for the past.
    pub reserve_usd: Option<Decimal>,
    pub dispersion_at_close: Decimal,
    pub dispersion_at_cutoff: Decimal,
    pub staleness_at_close: TimeDelta,
    pub staleness_at_cutoff: TimeDelta,
    /// The forecast's implied gap, for the data-sanity cap.
    #[serde(default)]
    pub implied_gap: Decimal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustFloors {
    pub min_weekend_volume_usd: Decimal,
    pub min_active_hours: usize,
    pub min_reserve_usd: Decimal,
    pub max_dispersion: Decimal,
    pub max_staleness: TimeDelta,
    /// Data-sanity cap on |implied gap|.
    pub max_move: Decimal,
}

impl Default for TrustFloors {
    /// Placeholders until the backtest sets them (Q-10 to Q-12).
    fn default() -> Self {
        Self {
            min_weekend_volume_usd: Decimal::from(10_000),
            min_active_hours: 12,
            min_reserve_usd: Decimal::from(50_000),
            max_dispersion: Decimal::new(2, 2), // 2%
            max_staleness: TimeDelta::hours(3),
            max_move: Decimal::new(5, 1), // 50%
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustResult {
    pub label: TrustLabel,
    /// Gates that failed; empty for Signal.
    pub failed: Vec<Gate>,
    /// Gates that couldn't be checked (e.g. depth in the backtest).
    pub skipped: Vec<Gate>,
}

/// MVP labelling: Noise if any gate fails, Signal if all checked gates pass.
pub fn assess(x: &TrustInputs, f: &TrustFloors) -> TrustResult {
    let mut failed = Vec::new();
    let mut skipped = Vec::new();
    if x.weekend_volume_usd < f.min_weekend_volume_usd {
        failed.push(Gate::Volume);
    }
    if x.active_hours < f.min_active_hours {
        failed.push(Gate::ActiveHours);
    }
    match x.reserve_usd {
        Some(r) if r < f.min_reserve_usd => failed.push(Gate::Depth),
        Some(_) => {}
        None => skipped.push(Gate::Depth),
    }
    if x.dispersion_at_close.max(x.dispersion_at_cutoff) > f.max_dispersion {
        failed.push(Gate::Disagreement);
    }
    if x.staleness_at_close.max(x.staleness_at_cutoff) > f.max_staleness {
        failed.push(Gate::Staleness);
    }
    if x.implied_gap.abs() > f.max_move {
        failed.push(Gate::MaxMove);
    }
    TrustResult {
        label: if failed.is_empty() {
            TrustLabel::Signal
        } else {
            TrustLabel::Noise
        },
        failed,
        skipped,
    }
}

/// (hits + 1) / (weekends + 2): a stock with few weekends starts near 50% (P-10).
pub fn smoothed_hit_rate(hits: usize, weekends: usize) -> Decimal {
    Decimal::from(hits + 1) / Decimal::from(weekends + 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn good() -> TrustInputs {
        TrustInputs {
            weekend_volume_usd: dec!(250000),
            active_hours: 60,
            reserve_usd: Some(dec!(2000000)),
            dispersion_at_close: dec!(0.002),
            dispersion_at_cutoff: dec!(0.004),
            staleness_at_close: TimeDelta::zero(),
            staleness_at_cutoff: TimeDelta::minutes(30),
            implied_gap: dec!(-0.266),
        }
    }

    #[test]
    fn liquid_stock_is_signal() {
        let r = assess(&good(), &TrustFloors::default());
        assert_eq!(r.label, TrustLabel::Signal);
        assert!(r.failed.is_empty() && r.skipped.is_empty());
    }

    type Case = (fn(&mut TrustInputs), Gate);

    #[test]
    fn each_gate_can_fail() {
        let f = TrustFloors::default();
        let cases: [Case; 6] = [
            (|x| x.weekend_volume_usd = dec!(500), Gate::Volume),
            (|x| x.active_hours = 3, Gate::ActiveHours),
            (|x| x.reserve_usd = Some(dec!(900)), Gate::Depth),
            (|x| x.dispersion_at_cutoff = dec!(0.05), Gate::Disagreement),
            (
                |x| x.staleness_at_close = TimeDelta::hours(5),
                Gate::Staleness,
            ),
            (|x| x.implied_gap = dec!(1.2099), Gate::MaxMove),
        ];
        for (change, gate) in cases {
            let mut x = good();
            change(&mut x);
            let r = assess(&x, &f);
            assert_eq!(r.label, TrustLabel::Noise, "{gate:?}");
            assert_eq!(r.failed, vec![gate]);
        }
    }

    #[test]
    fn unknown_depth_is_skipped_not_failed() {
        let mut x = good();
        x.reserve_usd = None;
        let r = assess(&x, &TrustFloors::default());
        assert_eq!(r.label, TrustLabel::Signal);
        assert_eq!(r.skipped, vec![Gate::Depth]);
    }

    #[test]
    fn hit_rate_smoothing() {
        assert_eq!(smoothed_hit_rate(0, 0), dec!(0.5));
        assert_eq!(
            smoothed_hit_rate(9, 10),
            Decimal::from(10) / Decimal::from(12)
        );
    }

    #[test]
    fn labels_match_the_database() {
        let all = [TrustLabel::Signal, TrustLabel::Mixed, TrustLabel::Noise];
        assert_eq!(all.map(TrustLabel::as_str), ["signal", "mixed", "noise"]);
    }
}
