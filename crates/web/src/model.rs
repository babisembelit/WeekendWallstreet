//! What the pages and the JSON API show. Platform-independent: filled from Neon
//! (Worker, preview server) or from `fixtures/preview.json` (preview server).
//!
//! Prices are display values here (f64). Storage and math stay in `numeric` /
//! `Decimal`; nothing on the website computes a forecast or a score, it only
//! aggregates scores the jobs wrote.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use wws_core::split::{period_of, Period};

/// One weekend with every stock's forecast and, once scored, its result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Weekend {
    /// Last session before the weekend (Thursday when Friday is a holiday).
    pub friday_date: NaiveDate,
    /// `live` (frozen at the cutoff) or `backtest` (labelled "backtested").
    pub kind: String,
    /// Preview data that is not a real forecast. Never true for rows from Neon.
    #[serde(default)]
    pub sample: bool,
    pub friday_close_at: DateTime<Utc>,
    pub cutoff_at: DateTime<Utc>,
    pub monday_open_at: DateTime<Utc>,
    pub t_m_at: Option<DateTime<Utc>>,
    /// When the live forecast was frozen; None for backtests.
    pub published_at: Option<DateTime<Utc>>,
    /// The forecast's fingerprint, written on Solana after the freeze. Live
    /// weekends only; None until anchored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    pub rows: Vec<Row>,
}

/// One row of `forecast_anchors`: the SHA-256 of a live forecast, sent as a
/// memo in a Solana transaction. See the methodology page for the recipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Anchor {
    /// Recipe version, e.g. `wws-forecast-v1`.
    pub scheme: String,
    /// SHA-256, 64 hex characters.
    pub hash: String,
    /// The memo text exactly as sent.
    pub memo: String,
    /// `mainnet-beta`, `devnet` or `testnet`.
    pub cluster: String,
    pub signature: String,
    pub anchored_at: DateTime<Utc>,
}

impl Anchor {
    /// Solana Explorer link; names the cluster unless it is mainnet.
    pub fn explorer_url(&self) -> String {
        let base = format!("https://explorer.solana.com/tx/{}", self.signature);
        if self.cluster == "mainnet-beta" {
            base
        } else {
            format!("{base}?cluster={}", self.cluster)
        }
    }

    /// "Solana devnet", "Solana mainnet".
    pub fn network(&self) -> String {
        match self.cluster.as_str() {
            "mainnet-beta" => "Solana mainnet".into(),
            c => format!("Solana {c}"),
        }
    }

    /// First 12 hex characters, for display.
    pub fn short_hash(&self) -> &str {
        self.hash.get(..12).unwrap_or(&self.hash)
    }
}

/// One stock on one weekend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub symbol: String,
    pub ticker: String,
    pub name: String,
    /// signal | mixed | noise
    pub label: String,
    pub t_f: f64,
    pub t_s: f64,
    /// ĝ = T_S / T_F − 1
    pub implied_gap: f64,
    /// Trust gates that failed; None when not recorded.
    pub failed_gates: Option<Vec<String>>,
    /// T_M: the token price after the open. None until scored, or when the T_M
    /// candle had no trade (left unscored, never filled in).
    pub t_m: Option<f64>,
    /// g = T_M / T_F − 1
    pub actual_gap: Option<f64>,
    /// None when |g| is under the deadband (no direction) or unscored.
    pub hit: Option<bool>,
    pub abs_error: Option<f64>,
    /// |g|: the error of the naive guess g = 0.
    pub naive_abs_error: Option<f64>,
    /// The stored `numeric` values as Postgres prints them (`numeric::text`), so
    /// anyone can recompute the forecast fingerprint from the API. None for
    /// preview data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact: Option<Exact>,
}

/// Exact `numeric::text` strings of a forecast, unrounded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Exact {
    pub t_f: String,
    pub t_s: String,
    pub implied_gap: String,
}

impl Row {
    pub fn is_scored(&self) -> bool {
        self.abs_error.is_some() && self.naive_abs_error.is_some()
    }
}

impl Weekend {
    pub fn period(&self) -> Period {
        period_of(self.friday_date)
    }

    pub fn is_live(&self) -> bool {
        self.kind == "live"
    }

    /// Any row scored: the page shows the Monday Scorecard, else the Sunday Forecast.
    pub fn is_scored(&self) -> bool {
        self.rows.iter().any(Row::is_scored)
    }

    pub fn summary(&self) -> Summary {
        Summary::of(self.rows.iter())
    }

    pub fn signal_summary(&self) -> Summary {
        Summary::of(self.rows.iter().filter(|r| r.label == "signal"))
    }

    pub fn noise_summary(&self) -> Summary {
        Summary::of(self.rows.iter().filter(|r| r.label == "noise"))
    }
}

/// Did the trust label pick out better forecasts? Some(false) when Signal's
/// skill is no better than Noise's; None when either can't be computed.
pub fn label_helped(signal: &Summary, noise: &Summary) -> Option<bool> {
    Some(signal.skill()? > noise.skill()?)
}

/// Aggregate of scored rows. Skill = 1 − Σ|ĝ − g| / Σ|g| against the naive g = 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub forecasts: usize,
    pub scored: usize,
    /// Scored rows with a direction (|g| above the deadband).
    pub with_direction: usize,
    pub hits: usize,
    pub sum_abs_error: f64,
    pub sum_naive_abs_error: f64,
}

impl Summary {
    pub fn of<'a>(rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut s = Summary::default();
        for r in rows {
            s.add(r);
        }
        s
    }

    pub fn add(&mut self, r: &Row) {
        self.forecasts += 1;
        let (Some(e), Some(n)) = (r.abs_error, r.naive_abs_error) else {
            return;
        };
        self.scored += 1;
        self.sum_abs_error += e;
        self.sum_naive_abs_error += n;
        if let Some(hit) = r.hit {
            self.with_direction += 1;
            self.hits += usize::from(hit);
        }
    }

    pub fn merge(&mut self, o: &Summary) {
        self.forecasts += o.forecasts;
        self.scored += o.scored;
        self.with_direction += o.with_direction;
        self.hits += o.hits;
        self.sum_abs_error += o.sum_abs_error;
        self.sum_naive_abs_error += o.sum_naive_abs_error;
    }

    /// None when nothing is scored or every g was zero.
    pub fn skill(&self) -> Option<f64> {
        (self.scored > 0 && self.sum_naive_abs_error > 0.0)
            .then(|| 1.0 - self.sum_abs_error / self.sum_naive_abs_error)
    }

    pub fn direction_accuracy(&self) -> Option<f64> {
        (self.with_direction > 0).then(|| self.hits as f64 / self.with_direction as f64)
    }

    /// Scored, and no better than the naive guess on error.
    pub fn loses_to_naive(&self) -> bool {
        self.skill().is_some_and(|s| s <= 0.0)
    }

    pub fn mean_abs_error(&self) -> Option<f64> {
        (self.scored > 0).then(|| self.sum_abs_error / self.scored as f64)
    }

    pub fn mean_naive_abs_error(&self) -> Option<f64> {
        (self.scored > 0).then(|| self.sum_naive_abs_error / self.scored as f64)
    }
}

/// The scorecard across weekends (P-2): holdout and live lead, tuning is shown
/// apart as "in sample".
#[derive(Debug, Clone, Serialize)]
pub struct Scorecard {
    pub periods: Vec<PeriodCard>,
}

impl Scorecard {
    /// Any live weekend scored yet. Until then the page shows a placeholder.
    pub fn has_live(&self) -> bool {
        self.periods.iter().any(|p| p.period == "live")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PeriodCard {
    /// live | holdout | tuning
    pub period: String,
    pub all: Summary,
    pub signal: Summary,
    pub noise: Summary,
    pub weekends: Vec<WeekendLine>,
    /// Every stock's scored rows, best skill first.
    pub stocks: Vec<StockLine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WeekendLine {
    pub friday_date: NaiveDate,
    pub kind: String,
    pub all: Summary,
    pub signal: Summary,
}

#[derive(Debug, Clone, Serialize)]
pub struct StockLine {
    pub symbol: String,
    pub name: String,
    pub all: Summary,
    /// Weekends the stock was labelled Signal.
    pub signal_weekends: usize,
}

/// Stocks scored on fewer weekends are listed after the ranked ones.
pub const MIN_WEEKENDS_TO_RANK: usize = 5;

/// Display order on the scorecard (P-2, TDD "Backtest and replay" rule 5).
const PERIOD_ORDER: [Period; 3] = [Period::Live, Period::Holdout, Period::Tuning];

impl Scorecard {
    pub fn build(weekends: &[Weekend]) -> Self {
        let periods = PERIOD_ORDER
            .iter()
            .filter_map(|&p| {
                let mut ws: Vec<&Weekend> = weekends
                    .iter()
                    .filter(|w| !w.sample && w.period() == p && w.is_scored())
                    .collect();
                if ws.is_empty() {
                    return None;
                }
                ws.sort_by_key(|w| std::cmp::Reverse(w.friday_date));
                let mut all = Summary::default();
                let mut signal = Summary::default();
                let mut noise = Summary::default();
                let mut stocks: std::collections::BTreeMap<&str, StockLine> = Default::default();
                let lines = ws
                    .iter()
                    .map(|w| {
                        let (a, s) = (w.summary(), w.signal_summary());
                        all.merge(&a);
                        signal.merge(&s);
                        noise.merge(&w.noise_summary());
                        for r in &w.rows {
                            let line = stocks.entry(&r.symbol).or_insert_with(|| StockLine {
                                symbol: r.symbol.clone(),
                                name: r.name.clone(),
                                all: Summary::default(),
                                signal_weekends: 0,
                            });
                            line.all.add(r);
                            line.signal_weekends += usize::from(r.label == "signal");
                        }
                        WeekendLine {
                            friday_date: w.friday_date,
                            kind: w.kind.clone(),
                            all: a,
                            signal: s,
                        }
                    })
                    .collect();
                let mut stocks: Vec<StockLine> = stocks.into_values().collect();
                // A stock scored on one or two weekends can show 100%: rank
                // those with enough weekends first, the rest after.
                stocks.sort_by(|a, b| {
                    let enough = |s: &StockLine| s.all.scored >= MIN_WEEKENDS_TO_RANK;
                    let key = |s: &StockLine| s.all.skill().unwrap_or(f64::NEG_INFINITY);
                    enough(b)
                        .cmp(&enough(a))
                        .then(key(b).total_cmp(&key(a)))
                        .then(a.symbol.cmp(&b.symbol))
                });
                Some(PeriodCard {
                    period: p.as_str().to_string(),
                    all,
                    signal,
                    noise,
                    weekends: lines,
                    stocks,
                })
            })
            .collect();
        Scorecard { periods }
    }
}

/// One stock across every weekend (P-11).
#[derive(Debug, Clone, Serialize)]
pub struct StockHistory {
    pub symbol: String,
    pub ticker: String,
    pub name: String,
    /// Newest first.
    pub entries: Vec<StockEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StockEntry {
    pub friday_date: NaiveDate,
    pub kind: String,
    /// live | holdout | tuning
    pub period: String,
    #[serde(flatten)]
    pub row: Row,
}

/// One period's line on a stock's page.
#[derive(Debug, Clone, Serialize)]
pub struct StockPeriod {
    pub period: String,
    pub all: Summary,
    pub signal_weekends: usize,
}

impl StockHistory {
    /// From weekends that each hold this stock's row (`source::stock_weekends`,
    /// or the preview file). None when no weekend has the stock.
    pub fn from_weekends(weekends: &[Weekend], symbol: &str) -> Option<Self> {
        let mut entries: Vec<StockEntry> = weekends
            .iter()
            .filter(|w| !w.sample)
            .filter_map(|w| {
                let row = w
                    .rows
                    .iter()
                    .find(|r| r.symbol.eq_ignore_ascii_case(symbol))?;
                Some(StockEntry {
                    friday_date: w.friday_date,
                    kind: w.kind.clone(),
                    period: w.period().as_str().to_string(),
                    row: row.clone(),
                })
            })
            .collect();
        entries.sort_by_key(|e| std::cmp::Reverse(e.friday_date));
        let first = &entries.first()?.row;
        Some(StockHistory {
            symbol: first.symbol.clone(),
            ticker: first.ticker.clone(),
            name: first.name.clone(),
            entries,
        })
    }

    /// Live, holdout, tuning, for periods the stock has rows in.
    pub fn periods(&self) -> Vec<StockPeriod> {
        PERIOD_ORDER
            .iter()
            .filter_map(|p| {
                let rows: Vec<&StockEntry> = self
                    .entries
                    .iter()
                    .filter(|e| e.period == p.as_str())
                    .collect();
                if rows.is_empty() {
                    return None;
                }
                Some(StockPeriod {
                    period: p.as_str().to_string(),
                    all: Summary::of(rows.iter().map(|e| &e.row)),
                    signal_weekends: rows.iter().filter(|e| e.row.label == "signal").count(),
                })
            })
            .collect()
    }
}

/// The weekend the home page shows: the newest one, live preferred on a tie.
pub fn latest(weekends: &[Weekend]) -> Option<&Weekend> {
    weekends
        .iter()
        .max_by(|a, b| (a.friday_date, a.is_live()).cmp(&(b.friday_date, b.is_live())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, gh: f64, g: Option<f64>) -> Row {
        Row {
            symbol: "X".into(),
            ticker: "X".into(),
            name: "X".into(),
            label: label.into(),
            t_f: 100.0,
            t_s: 100.0 * (1.0 + gh),
            implied_gap: gh,
            failed_gates: None,
            t_m: g.map(|g| 100.0 * (1.0 + g)),
            actual_gap: g,
            hit: g.and_then(|g| (g.abs() >= 0.001).then_some((gh > 0.0) == (g > 0.0))),
            abs_error: g.map(|g| (gh - g).abs()),
            exact: None,
            naive_abs_error: g.map(f64::abs),
        }
    }

    #[test]
    fn summary_skill_and_direction() {
        let rows = [
            row("signal", 0.02, Some(0.04)),  // err .02, naive .04, hit
            row("signal", 0.01, Some(-0.01)), // err .02, naive .01, miss
            row("noise", 0.03, Some(0.0005)), // no direction, err .0295
            row("signal", 0.05, None),        // unscored
        ];
        let s = Summary::of(rows.iter());
        assert_eq!(
            (s.forecasts, s.scored, s.with_direction, s.hits),
            (4, 3, 2, 1)
        );
        let skill = s.skill().unwrap();
        assert!((skill - (1.0 - 0.0695 / 0.0505)).abs() < 1e-12);
        assert_eq!(s.direction_accuracy(), Some(0.5));
        assert_eq!(Summary::default().skill(), None);
    }

    #[test]
    fn label_check() {
        let sig = Summary::of([row("signal", 0.02, Some(0.04))].iter()); // skill 0.5
        let noi = Summary::of([row("noise", 0.03, Some(0.04))].iter()); // skill 0.75
        assert_eq!(label_helped(&sig, &noi), Some(false));
        assert_eq!(label_helped(&noi, &sig), Some(true));
        assert_eq!(label_helped(&sig, &Summary::default()), None);
    }

    #[test]
    fn stock_history_picks_one_stock_newest_first() {
        let t = "2026-11-20T21:00:00Z".parse().unwrap();
        let w = |d: &str, sym: &str| Weekend {
            friday_date: d.parse().unwrap(),
            kind: "backtest".into(),
            sample: false,
            friday_close_at: t,
            cutoff_at: t,
            monday_open_at: t,
            t_m_at: None,
            published_at: None,
            anchor: None,
            rows: vec![Row {
                symbol: sym.into(),
                ..row("signal", 0.02, Some(0.03))
            }],
        };
        let ws = [
            w("2026-01-09", "NVDAX"),
            w("2026-11-20", "NVDAX"),
            w("2026-11-13", "SPYX"),
        ];
        let h = StockHistory::from_weekends(&ws, "nvdax").unwrap();
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.entries[0].friday_date.to_string(), "2026-11-20");
        let periods: Vec<_> = h.periods().into_iter().map(|p| p.period).collect();
        assert_eq!(periods, ["holdout", "tuning"]);
        assert!(StockHistory::from_weekends(&ws, "AAPLX").is_none());
    }

    #[test]
    fn scorecard_orders_periods_and_skips_samples() {
        let t = "2026-11-20T21:00:00Z".parse().unwrap();
        let w = |d: &str, sample: bool| Weekend {
            friday_date: d.parse().unwrap(),
            kind: "backtest".into(),
            sample,
            friday_close_at: t,
            cutoff_at: t,
            monday_open_at: t,
            t_m_at: None,
            published_at: None,
            anchor: None,
            rows: vec![row("signal", 0.02, Some(0.03))],
        };
        let card = Scorecard::build(&[
            w("2026-01-09", false),
            w("2026-11-20", false),
            w("2026-12-04", true),
        ]);
        let names: Vec<_> = card.periods.iter().map(|p| p.period.as_str()).collect();
        assert_eq!(names, ["holdout", "tuning"]);
    }
}
