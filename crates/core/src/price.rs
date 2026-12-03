//! Token price at an instant, from hourly pool candles (Q-11 is a parameter).
//!
//! Rules that hold for every option:
//! - only candles that *end* at or before the instant are used, so a backtest
//!   never sees the future;
//! - hours without swaps have no candle (CoinGecko skips them), so a price can
//!   be stale; past `max_staleness` the pool gives no price (N-2: never filled in).

use chrono::{DateTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

/// One hourly candle in USD for the stock's token; `at` is the candle start.
#[derive(Debug, Clone, PartialEq)]
pub struct Candle {
    pub at: DateTime<Utc>,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume_usd: Decimal,
}

impl Candle {
    pub fn end(&self) -> DateTime<Utc> {
        self.at + TimeDelta::hours(1)
    }
}

/// One pool's candles, sorted oldest first.
#[derive(Debug, Clone, Copy)]
pub struct PoolCandles<'a> {
    pub pool: &'a str,
    pub candles: &'a [Candle],
}

/// Which value inside the candles stands for "the price at t".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandleField {
    /// Close of the latest candle ending at or before t. Proposal default.
    LastClose,
    /// Volume-weighted typical price ((h+l+c)/3) of candles ending in (t - window, t].
    /// Smooths single trades in thin pools; lags real moves by about window/2.
    Vwap { window: TimeDelta },
}

/// How a stock's pools combine into one price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolWeighting {
    /// The first pool (callers order pools deepest first) that has a price.
    Deepest,
    /// Weight each pool's price by its volume over `volume_window` before t.
    VolumeWeighted,
    /// Median of the pools' prices.
    Median,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceRule {
    pub field: CandleField,
    pub weighting: PoolWeighting,
    /// A pool whose last candle ended longer ago than this gives no price.
    pub max_staleness: TimeDelta,
    /// Lookback for volume weights and the reported volume.
    pub volume_window: TimeDelta,
}

impl Default for PriceRule {
    /// Proposal until Q-11 is answered: last close, volume-weighted across
    /// pools, stale after 6 hours, 24-hour volume window.
    fn default() -> Self {
        Self {
            field: CandleField::LastClose,
            weighting: PoolWeighting::VolumeWeighted,
            max_staleness: TimeDelta::hours(6),
            volume_window: TimeDelta::hours(24),
        }
    }
}

/// One pool's view at t.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoolPrice {
    pub pool: String,
    pub price: Decimal,
    /// t minus the end of the newest candle used.
    pub staleness: TimeDelta,
    /// Volume in (t - volume_window, t].
    pub volume_usd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PricePoint {
    pub at: DateTime<Utc>,
    pub price: Decimal,
    /// Pools that contributed (with their weights' inputs).
    pub pools: Vec<PoolPrice>,
    /// Largest |pool price / combined price - 1| across pools with a price.
    /// Zero with one pool. Feeds the disagreement gate.
    pub dispersion: Decimal,
    /// Total volume across pools in the volume window.
    pub volume_usd: Decimal,
}

/// One pool's price at t, or None if it has no usable candle.
pub fn pool_price_at(pc: PoolCandles<'_>, t: DateTime<Utc>, rule: &PriceRule) -> Option<PoolPrice> {
    // Candles ending at or before t; the slice is sorted by start.
    let done = pc.candles.partition_point(|c| c.end() <= t);
    let past = &pc.candles[..done];
    let last = past.last()?;
    let staleness = t - last.end();
    if staleness > rule.max_staleness {
        return None;
    }
    let in_window = |w: TimeDelta| past.iter().rev().take_while(move |c| c.end() > t - w);
    let volume_usd = in_window(rule.volume_window).map(|c| c.volume_usd).sum();
    let price = match rule.field {
        CandleField::LastClose => last.close,
        CandleField::Vwap { window } => {
            let (mut pv, mut v) = (Decimal::ZERO, Decimal::ZERO);
            for c in in_window(window) {
                let typical = (c.high + c.low + c.close) / Decimal::from(3);
                pv += typical * c.volume_usd;
                v += c.volume_usd;
            }
            if v.is_zero() {
                return None;
            }
            pv / v
        }
    };
    if price <= Decimal::ZERO {
        return None;
    }
    Some(PoolPrice {
        pool: pc.pool.to_string(),
        price,
        staleness,
        volume_usd,
    })
}

/// The stock's token price at t across its pools, or None if no pool has one.
pub fn price_at(
    pools: &[PoolCandles<'_>],
    t: DateTime<Utc>,
    rule: &PriceRule,
) -> Option<PricePoint> {
    let all: Vec<PoolPrice> = pools
        .iter()
        .filter_map(|pc| pool_price_at(*pc, t, rule))
        .collect();
    if all.is_empty() {
        return None;
    }
    let volume_usd: Decimal = all.iter().map(|p| p.volume_usd).sum();
    let price = match rule.weighting {
        PoolWeighting::Deepest => all[0].price,
        PoolWeighting::VolumeWeighted => {
            if volume_usd.is_zero() {
                all[0].price
            } else {
                all.iter().map(|p| p.price * p.volume_usd).sum::<Decimal>() / volume_usd
            }
        }
        PoolWeighting::Median => {
            let mut v: Vec<Decimal> = all.iter().map(|p| p.price).collect();
            v.sort();
            let n = v.len();
            if n % 2 == 1 {
                v[n / 2]
            } else {
                (v[n / 2 - 1] + v[n / 2]) / Decimal::TWO
            }
        }
    };
    let dispersion = all
        .iter()
        .map(|p| (p.price / price - Decimal::ONE).abs())
        .max()
        .unwrap_or_default();
    let pools = match rule.weighting {
        PoolWeighting::Deepest => vec![all[0].clone()],
        _ => all,
    };
    Some(PricePoint {
        at: t,
        price,
        pools,
        dispersion,
        volume_usd,
    })
}

/// Total volume across pools for candles that end in (from, to].
pub fn volume_between(
    pools: &[PoolCandles<'_>],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Decimal {
    pools
        .iter()
        .flat_map(|pc| pc.candles.iter())
        .filter(|c| c.end() > from && c.end() <= to)
        .map(|c| c.volume_usd)
        .sum()
}

/// Hours in (from, to] that had at least one swap in any pool.
pub fn active_hours_between(
    pools: &[PoolCandles<'_>],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> usize {
    let mut hours: Vec<DateTime<Utc>> = pools
        .iter()
        .flat_map(|pc| pc.candles.iter())
        .filter(|c| c.end() > from && c.end() <= to && c.volume_usd > Decimal::ZERO)
        .map(|c| c.at)
        .collect();
    hours.sort();
    hours.dedup();
    hours.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn t(h: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_764_000_000 + h * 3600, 0).unwrap()
    }
    fn c(h: i64, close: Decimal, vol: Decimal) -> Candle {
        Candle {
            at: t(h),
            open: close,
            high: close + dec!(1),
            low: close - dec!(1),
            close,
            volume_usd: vol,
        }
    }
    fn rule(field: CandleField, weighting: PoolWeighting) -> PriceRule {
        PriceRule {
            field,
            weighting,
            ..PriceRule::default()
        }
    }

    #[test]
    fn last_close_never_looks_ahead() {
        let a = [
            c(0, dec!(100), dec!(10)),
            c(1, dec!(101), dec!(10)),
            c(2, dec!(150), dec!(10)),
        ];
        let pc = PoolCandles {
            pool: "a",
            candles: &a,
        };
        let r = PriceRule::default();
        // At t(2) the candle starting at t(2) hasn't ended: use the one ending at t(2).
        let p = pool_price_at(pc, t(2), &r).unwrap();
        assert_eq!(p.price, dec!(101));
        assert_eq!(p.staleness, TimeDelta::zero());
        // Half an hour into the next candle: still 101, 30 minutes stale.
        let p = pool_price_at(pc, t(2) + TimeDelta::minutes(30), &r).unwrap();
        assert_eq!(p.price, dec!(101));
        assert_eq!(p.staleness, TimeDelta::minutes(30));
    }

    #[test]
    fn stale_pool_gives_no_price() {
        let a = [c(0, dec!(100), dec!(10))];
        let pc = PoolCandles {
            pool: "a",
            candles: &a,
        };
        let r = PriceRule::default(); // 6 h limit
        assert!(pool_price_at(pc, t(7), &r).is_some()); // ended at t(1): 6 h stale
        assert!(pool_price_at(pc, t(8), &r).is_none());
        assert!(pool_price_at(pc, t(0), &r).is_none()); // nothing ended yet
    }

    #[test]
    fn vwap_uses_typical_price_inside_the_window() {
        // Typical = close here (high/low are close ± 1).
        let a = [
            c(0, dec!(90), dec!(100)),
            c(1, dec!(100), dec!(1)),
            c(2, dec!(110), dec!(3)),
        ];
        let pc = PoolCandles {
            pool: "a",
            candles: &a,
        };
        let r = rule(
            CandleField::Vwap {
                window: TimeDelta::hours(2),
            },
            PoolWeighting::Deepest,
        );
        // Window (t(1), t(3)]: candles 1 and 2 -> (100*1 + 110*3) / 4
        assert_eq!(pool_price_at(pc, t(3), &r).unwrap().price, dec!(107.5));
    }

    #[test]
    fn combining_pools() {
        let a = [c(0, dec!(100), dec!(300))];
        let b = [c(0, dec!(104), dec!(100))];
        let z = [c(0, dec!(400), dec!(0))]; // no volume: counts in median only
        let pools = [
            PoolCandles {
                pool: "a",
                candles: &a,
            },
            PoolCandles {
                pool: "b",
                candles: &b,
            },
        ];
        let at = t(1);
        let deep = price_at(
            &pools,
            at,
            &rule(CandleField::LastClose, PoolWeighting::Deepest),
        )
        .unwrap();
        assert_eq!(deep.price, dec!(100));
        assert_eq!(deep.pools.len(), 1);
        let vw = price_at(
            &pools,
            at,
            &rule(CandleField::LastClose, PoolWeighting::VolumeWeighted),
        )
        .unwrap();
        assert_eq!(vw.price, dec!(101)); // (100*300 + 104*100) / 400
        assert_eq!(vw.volume_usd, dec!(400));
        // Dispersion: |104/101 - 1| is the largest.
        assert_eq!(vw.dispersion.round_dp(6), dec!(0.029703));

        let three = [
            PoolCandles {
                pool: "a",
                candles: &a,
            },
            PoolCandles {
                pool: "b",
                candles: &b,
            },
            PoolCandles {
                pool: "z",
                candles: &z,
            },
        ];
        let med = price_at(
            &three,
            at,
            &rule(CandleField::LastClose, PoolWeighting::Median),
        )
        .unwrap();
        assert_eq!(med.price, dec!(104));
    }

    #[test]
    fn volume_and_active_hours() {
        let a = [
            c(0, dec!(1), dec!(5)),
            c(1, dec!(1), dec!(0)),
            c(3, dec!(1), dec!(7)),
        ];
        let b = [c(0, dec!(1), dec!(2))];
        let pools = [
            PoolCandles {
                pool: "a",
                candles: &a,
            },
            PoolCandles {
                pool: "b",
                candles: &b,
            },
        ];
        assert_eq!(volume_between(&pools, t(0), t(4)), dec!(14));
        assert_eq!(volume_between(&pools, t(1), t(4)), dec!(7));
        // Hours with swaps: t(0) (both pools, counted once) and t(3).
        assert_eq!(active_hours_between(&pools, t(0), t(4)), 2);
    }
}
