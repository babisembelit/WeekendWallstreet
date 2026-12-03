//! Forecast and scoring math (TDD: Forecast math, Scoring).
//!
//! C_F real Friday close, T_F token price at that close, T_S token price at the
//! Sunday cutoff, O_M real Monday open.
//!   implied gap  ĝ = T_S / T_F − 1      (T_F as base removes any standing premium)
//!   implied open Ô = C_F · (1 + ĝ)
//!   actual gap   g = O_M / C_F − 1
//! Naive baseline: Monday opens at Friday's close, so its error is |g|.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forecast {
    pub c_f: Decimal,
    pub t_f: Decimal,
    pub t_s: Decimal,
    /// ĝ
    pub implied_gap: Decimal,
    /// Ô
    pub implied_open: Decimal,
}

/// None when any input is zero or negative (N-2: never invent a price).
pub fn forecast(c_f: Decimal, t_f: Decimal, t_s: Decimal) -> Option<Forecast> {
    if c_f <= Decimal::ZERO || t_f <= Decimal::ZERO || t_s <= Decimal::ZERO {
        return None;
    }
    let implied_gap = t_s / t_f - Decimal::ONE;
    Some(Forecast {
        c_f,
        t_f,
        t_s,
        implied_gap,
        implied_open: c_f * (Decimal::ONE + implied_gap),
    })
}

/// How near-zero gaps count for direction (Q-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreRule {
    /// |g| below this has no direction: `hit` is None and the weekend is left
    /// out of direction accuracy, but still counts for error and skill.
    pub near_zero: Decimal,
}

impl Default for ScoreRule {
    /// Proposal until Q-12: 0.1% (10 basis points).
    fn default() -> Self {
        Self {
            near_zero: Decimal::new(1, 3),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    pub actual_open: Decimal,
    /// g
    pub actual_gap: Decimal,
    /// sign(ĝ) == sign(g); None when |g| is near zero, or ĝ is exactly zero.
    pub hit: Option<bool>,
    /// |ĝ − g|
    pub abs_error: Decimal,
    /// |g|
    pub naive_abs_error: Decimal,
    /// ĝ / g, the share of the gap the forecast called; None when g is near zero.
    pub captured: Option<Decimal>,
}

pub fn score(f: &Forecast, actual_open: Decimal, rule: &ScoreRule) -> Option<Score> {
    if actual_open <= Decimal::ZERO {
        return None;
    }
    let g = actual_open / f.c_f - Decimal::ONE;
    let g_hat = f.implied_gap;
    let near_zero = g.abs() < rule.near_zero;
    let hit = if near_zero || g_hat.is_zero() {
        None
    } else {
        Some(g_hat.is_sign_positive() == g.is_sign_positive())
    };
    Some(Score {
        actual_open,
        actual_gap: g,
        hit,
        abs_error: (g_hat - g).abs(),
        naive_abs_error: g.abs(),
        captured: if near_zero { None } else { Some(g_hat / g) },
    })
}

/// Totals over many scored forecasts (one stock, or all of them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub n: usize,
    /// Forecasts with a direction (hit is Some).
    pub n_direction: usize,
    pub hits: usize,
    /// hits / n_direction
    pub direction_accuracy: Option<Decimal>,
    /// Mean |ĝ − g|
    pub mae: Option<Decimal>,
    /// Mean |g|
    pub naive_mae: Option<Decimal>,
    /// 1 − mae / naive_mae; above 0 means the forecast beats "opens at Friday's close".
    pub skill: Option<Decimal>,
}

pub fn summarize<'a>(scores: impl IntoIterator<Item = &'a Score>) -> Summary {
    let (mut n, mut n_dir, mut hits) = (0usize, 0usize, 0usize);
    let (mut err, mut naive) = (Decimal::ZERO, Decimal::ZERO);
    for s in scores {
        n += 1;
        err += s.abs_error;
        naive += s.naive_abs_error;
        if let Some(h) = s.hit {
            n_dir += 1;
            hits += usize::from(h);
        }
    }
    let mean = |x: Decimal| (n > 0).then(|| x / Decimal::from(n));
    let (mae, naive_mae) = (mean(err), mean(naive));
    Summary {
        n,
        n_direction: n_dir,
        hits,
        direction_accuracy: (n_dir > 0).then(|| Decimal::from(hits) / Decimal::from(n_dir)),
        mae,
        naive_mae,
        // From the sums, not the means: same value, one division fewer.
        skill: (n > 0 && !naive.is_zero()).then(|| Decimal::ONE - err / naive),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn nvda_thanksgiving_weekend() {
        // 27-30 Nov 2026: C_F 150.49, O_M 147.32 (Massive); token prices illustrative.
        let f = forecast(dec!(150.49), dec!(149.45), dec!(147.50)).unwrap();
        assert_eq!(f.implied_gap.round_dp(6), dec!(-0.013048));
        assert_eq!(f.implied_open.round_dp(2), dec!(148.53));
        let s = score(&f, dec!(147.32), &ScoreRule::default()).unwrap();
        assert_eq!(s.actual_gap.round_dp(6), dec!(-0.021065));
        assert_eq!(s.hit, Some(true));
        assert_eq!(s.abs_error.round_dp(6), dec!(0.008017));
        assert_eq!(s.naive_abs_error.round_dp(6), dec!(0.021065));
        assert_eq!(s.captured.unwrap().round_dp(3), dec!(0.619));
    }

    #[test]
    fn standing_premium_does_not_count_as_a_gap() {
        // Token trades 2% over the stock all weekend: no move, no gap.
        let f = forecast(dec!(100), dec!(102), dec!(102)).unwrap();
        assert_eq!(f.implied_gap, Decimal::ZERO);
        assert_eq!(f.implied_open, dec!(100));
    }

    #[test]
    fn bad_inputs_give_no_forecast() {
        assert!(forecast(dec!(0), dec!(1), dec!(1)).is_none());
        assert!(forecast(dec!(1), dec!(-1), dec!(1)).is_none());
        let f = forecast(dec!(1), dec!(1), dec!(1)).unwrap();
        assert!(score(&f, dec!(0), &ScoreRule::default()).is_none());
    }

    #[test]
    fn near_zero_gap_has_no_direction_but_counts_for_error() {
        let f = forecast(dec!(100), dec!(100), dec!(101)).unwrap(); // ĝ = +1%
        let s = score(&f, dec!(100.05), &ScoreRule::default()).unwrap(); // g = +0.05%
        assert_eq!(s.hit, None);
        assert_eq!(s.captured, None);
        assert_eq!(s.abs_error, dec!(0.0095));
    }

    #[test]
    fn miss_and_summary() {
        let rule = ScoreRule::default();
        let up = forecast(dec!(100), dec!(100), dec!(102)).unwrap(); // ĝ = +2%
        let hit = score(&up, dec!(101), &rule).unwrap(); // g = +1%: hit, err 1%
        let miss = score(&up, dec!(99), &rule).unwrap(); // g = -1%: miss, err 3%
        let flat = score(&up, dec!(100), &rule).unwrap(); // g = 0: no direction, err 2%
        assert_eq!(miss.hit, Some(false));

        let s = summarize([&hit, &miss, &flat]);
        assert_eq!((s.n, s.n_direction, s.hits), (3, 2, 1));
        assert_eq!(s.direction_accuracy, Some(dec!(0.5)));
        assert_eq!(s.mae, Some(dec!(0.02)));
        assert_eq!(s.naive_mae.unwrap().round_dp(6), dec!(0.006667));
        assert_eq!(s.skill, Some(dec!(-2))); // much worse than naive here
    }

    #[test]
    fn empty_summary() {
        let s = summarize(std::iter::empty());
        assert_eq!(s.n, 0);
        assert_eq!(s.skill, None);
        assert_eq!(s.direction_accuracy, None);
    }
}
