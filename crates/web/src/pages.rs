//! Askama page types. Platform-independent: the Worker and the native preview
//! server render the same pages.

use askama::Template;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};

use crate::chart;
use crate::model::{Row, Scorecard, StockHistory, StockPeriod, Summary, Weekend};

/// The public address, for embed snippets that are pasted elsewhere.
pub const SITE_URL: &str = "https://app.weekendwallstreet.workers.dev";

/// Links in the weekend switcher.
#[derive(Debug, Clone)]
pub struct WeekendLink {
    pub friday_date: NaiveDate,
    pub kind: String,
    pub scored: bool,
}

impl WeekendLink {
    pub fn of(w: &Weekend) -> Self {
        WeekendLink {
            friday_date: w.friday_date,
            kind: w.kind.clone(),
            scored: w.is_scored(),
        }
    }
}

/// One weekend: the Sunday Forecast (P-1) before T_M, the Monday Scorecard (P-3) after.
#[derive(Template)]
#[template(path = "weekend.html")]
pub struct WeekendPage {
    pub nav: &'static str,
    pub w: Weekend,
    pub rows: Vec<Row>,
    pub all: Summary,
    pub signal: Summary,
    pub noise: Summary,
    pub chart_svg: Option<String>,
    pub others: Vec<WeekendLink>,
}

impl WeekendPage {
    pub fn new(w: Weekend, others: Vec<WeekendLink>) -> Self {
        let mut rows = w.rows.clone();
        rows.sort_by(|a, b| {
            label_rank(&a.label)
                .cmp(&label_rank(&b.label))
                .then(b.implied_gap.abs().total_cmp(&a.implied_gap.abs()))
        });
        let chart_svg = w.is_scored().then(|| {
            chart::forecast_vs_outcome(
                &w.rows,
                &format!(
                    "Forecast against outcome, weekend of {}",
                    crate::fmt::date(w.friday_date)
                ),
            )
        });
        WeekendPage {
            nav: "weekend",
            all: w.summary(),
            signal: w.signal_summary(),
            noise: w.noise_summary(),
            rows,
            chart_svg,
            others,
            w,
        }
    }

    pub fn label_helped(&self) -> Option<bool> {
        crate::model::label_helped(&self.signal, &self.noise)
    }

    pub fn period(&self) -> &'static str {
        self.w.period().as_str()
    }

    /// When the weekend is (or will be) scored. T_M is stored with the weekend;
    /// if it is ever missing, fall back to 90 minutes after the open (11:00 ET).
    pub fn scored_at(&self) -> DateTime<Utc> {
        self.w
            .t_m_at
            .unwrap_or(self.w.monday_open_at + TimeDelta::minutes(90))
    }

    /// Skill above zero: the weekend prices beat "no move".
    pub fn beat_naive(&self) -> bool {
        self.all.skill().is_some_and(|s| s > 0.0)
    }

    /// When the live forecast was frozen (the cutoff if not recorded).
    pub fn frozen_at(&self) -> DateTime<Utc> {
        self.w.published_at.unwrap_or(self.w.cutoff_at)
    }

    /// The `<img>` address of this weekend's standalone chart (scored weekends only).
    pub fn embed_src(&self) -> String {
        format!("{SITE_URL}/embed/weekends/{}.svg", self.w.friday_date)
    }

    pub fn embed_alt(&self) -> String {
        crate::fmt::weekend_chart_title(self.w.friday_date)
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let n = |l: &str| self.rows.iter().filter(|r| r.label == l).count();
        (n("signal"), n("mixed"), n("noise"))
    }
}

/// A move smaller than this counts as flat (the scoring deadband, 0.25%).
pub const NEAR_ZERO: f64 = 0.0025;

/// One row of the summary panel's "Biggest moves" list.
pub struct Mover {
    pub symbol: String,
    pub name: String,
    pub gap: f64,
    /// Bar length, percent of the largest of the list.
    pub width: f64,
}

/// Summary panel (design row 15).
impl WeekendPage {
    /// The 4 largest Signal moves by |ĝ|; if there is no Signal row, the 4
    /// largest overall. The bool says whether they are Signal.
    pub fn movers(&self) -> (bool, Vec<Mover>) {
        let signal: Vec<&Row> = self.rows.iter().filter(|r| r.label == "signal").collect();
        let from_signal = !signal.is_empty();
        let mut pick: Vec<&Row> = if from_signal {
            signal
        } else {
            self.rows.iter().collect()
        };
        pick.retain(|r| r.implied_gap.is_finite());
        pick.sort_by(|a, b| b.implied_gap.abs().total_cmp(&a.implied_gap.abs()));
        pick.truncate(4);
        let max = pick.first().map(|r| r.implied_gap.abs()).unwrap_or(0.0);
        let movers = pick
            .into_iter()
            .map(|r| Mover {
                symbol: r.symbol.clone(),
                name: r.name.clone(),
                gap: r.implied_gap,
                width: if max > 0.0 {
                    (r.implied_gap.abs() / max * 100.0).max(2.0)
                } else {
                    0.0
                },
            })
            .collect();
        (from_signal, movers)
    }

    /// Signal rows pointing up, down, or flat (|ĝ| under the deadband).
    pub fn signal_dirs(&self) -> (usize, usize, usize) {
        let mut d = (0, 0, 0);
        for r in self.rows.iter().filter(|r| r.label == "signal") {
            if r.implied_gap >= NEAR_ZERO {
                d.0 += 1;
            } else if r.implied_gap <= -NEAR_ZERO {
                d.1 += 1;
            } else {
                d.2 += 1;
            }
        }
        d
    }

    /// Why Noise rows are Noise, in words: the 1–2 most common failed gates.
    pub fn noise_reason(&self) -> String {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for r in self.rows.iter().filter(|r| r.label != "signal") {
            for g in r.failed_gates.iter().flatten() {
                match counts.iter_mut().find(|(k, _)| k == g) {
                    Some(c) => c.1 += 1,
                    None => counts.push((g.clone(), 1)),
                }
            }
        }
        // Stable sort keeps first-seen order on ties.
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        let words: Vec<&str> = counts
            .iter()
            .take(2)
            .map(|(g, _)| match g.as_str() {
                "volume" => "thin volume",
                "depth" => "shallow pools",
                "active_hours" => "few active hours",
                "disagreement" => "pools disagree",
                "staleness" => "stale prices",
                "max_move" => "broken candles",
                _ => "other checks",
            })
            .collect();
        match words.as_slice() {
            [] => "too thin or stale to trust".into(),
            [a] => format!("mostly {a}"),
            [a, b] => format!("mostly {a} or {b}"),
            _ => unreachable!(),
        }
    }

    /// "a third smaller", "12% larger": how the forecast's error compares
    /// with the naive guess, from skill = 1 − error / naive error.
    pub fn skill_phrase(&self) -> Option<String> {
        let s = self.all.skill()?;
        let a = s.abs();
        let pct = (a * 100.0).round();
        if pct == 0.0 {
            return Some("the same size as".into());
        }
        if s < 0.0 {
            return Some(format!("{pct:.0}% larger than"));
        }
        for (v, w) in [
            (0.5, "half"),
            (1.0 / 3.0, "a third"),
            (0.25, "a quarter"),
            (0.2, "a fifth"),
            (0.1, "a tenth"),
        ] {
            if (a - v).abs() <= 0.02 {
                return Some(format!("{w} smaller than"));
            }
        }
        Some(format!("{pct:.0}% smaller than"))
    }

    pub fn wrong(&self) -> usize {
        self.all.with_direction - self.all.hits
    }

    /// Percent widths of the right/wrong split.
    pub fn right_width(&self) -> f64 {
        self.all.direction_accuracy().unwrap_or(0.0) * 100.0
    }

    /// Bar widths for mean error: (forecast, naive), scaled to the larger.
    pub fn err_widths(&self) -> (f64, f64) {
        let (Some(f), Some(n)) = (self.all.mean_abs_error(), self.all.mean_naive_abs_error())
        else {
            return (0.0, 0.0);
        };
        let m = f.max(n);
        if m <= 0.0 {
            return (0.0, 0.0);
        }
        (f / m * 100.0, n / m * 100.0)
    }

    /// One honest sentence on whether the trust label helped this weekend.
    pub fn helped_sentence(&self) -> &'static str {
        let (Some(s), Some(n)) = (self.signal.skill(), self.noise.skill()) else {
            return "Too few scored stocks in one group to compare this weekend.";
        };
        // Both below the naive guess: say so, rather than call the lesser loss "better".
        if s <= 0.0 && n <= 0.0 {
            return if s > n {
                "This weekend Signal lost less than Noise, but both did worse than the naive guess."
            } else if n > s {
                "This weekend Noise lost less than Signal, and both did worse than the naive guess."
            } else {
                "This weekend Signal and Noise did equally, and both did worse than the naive guess."
            };
        }
        if s > n {
            "This weekend Signal did better."
        } else {
            "This weekend Signal did no better than Noise."
        }
    }
}

fn label_rank(l: &str) -> u8 {
    match l {
        "signal" => 0,
        "mixed" => 1,
        _ => 2,
    }
}

/// One stock across every weekend (P-11).
#[derive(Template)]
#[template(path = "stock.html")]
pub struct StockPage {
    pub nav: &'static str,
    pub h: StockHistory,
    pub periods: Vec<StockPeriod>,
    pub chart_svg: Option<String>,
}

impl StockPage {
    pub fn new(h: StockHistory) -> Self {
        let periods = h.periods();
        let chart_svg = h.entries.iter().any(|e| e.row.is_scored()).then(|| {
            chart::named_forecast_vs_outcome(
                h.entries
                    .iter()
                    .map(|e| (e.friday_date.to_string(), &e.row)),
                &format!("{}: forecast against outcome, every weekend", h.symbol),
            )
        });
        StockPage {
            nav: "scorecard",
            h,
            periods,
            chart_svg,
        }
    }

    pub fn embed_src(&self) -> String {
        format!("{SITE_URL}/embed/stocks/{}.svg", self.h.symbol)
    }

    pub fn embed_alt(&self) -> String {
        format!(
            "Weekend Wall Street: {} forecast against outcome",
            self.h.symbol
        )
    }
}

/// Every scored weekend, holdout and live first, tuning apart (P-2).
#[derive(Template)]
#[template(path = "scorecard.html")]
pub struct ScorecardPage {
    pub nav: &'static str,
    pub card: Scorecard,
}

impl ScorecardPage {
    pub fn new(weekends: &[Weekend]) -> Self {
        ScorecardPage {
            nav: "scorecard",
            card: Scorecard::build(weekends),
        }
    }
}

/// P-15.
#[derive(Template)]
#[template(path = "methodology.html")]
pub struct MethodologyPage {
    pub nav: &'static str,
}

impl Default for MethodologyPage {
    fn default() -> Self {
        MethodologyPage { nav: "methodology" }
    }
}

/// The home page before any forecast exists: what the site does and when the
/// first forecast lands.
#[derive(Template)]
#[template(path = "welcome.html")]
pub struct WelcomePage {
    pub nav: &'static str,
}

impl Default for WelcomePage {
    fn default() -> Self {
        WelcomePage { nav: "weekend" }
    }
}

/// No data yet, unknown weekend, or the database is unreachable.
#[derive(Template)]
#[template(path = "message.html")]
pub struct MessagePage {
    pub nav: &'static str,
    pub heading: String,
    pub body: String,
}

impl MessagePage {
    pub fn new(heading: impl Into<String>, body: impl Into<String>) -> Self {
        MessagePage {
            nav: "",
            heading: heading.into(),
            body: body.into(),
        }
    }
}

/// One row read from the database: the Q-23 probe, kept at /_probe.
#[derive(Debug, Clone)]
pub struct DbProbe {
    pub database: String,
    pub server_version: String,
    pub server_time: String,
}

#[derive(Template)]
#[template(path = "probe.html")]
pub struct ProbePage {
    pub probe: Result<DbProbe, String>,
}

pub const STYLE_CSS: &str = include_str!("../static/style.css");

/// Short fingerprint of the stylesheet, added to its link as `?v=` so a new
/// deploy is never shown with a cached older stylesheet.
pub fn style_version() -> String {
    // FNV-1a, 32-bit: stable across builds, no dependency.
    let h = STYLE_CSS.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{h:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview() -> Vec<Weekend> {
        crate::source::from_json(include_str!("../fixtures/preview.json")).unwrap()
    }

    #[test]
    fn renders_forecast_and_scorecard_states() {
        let ws = preview();
        let links: Vec<_> = ws.iter().map(WeekendLink::of).collect();
        for w in &ws {
            let html = WeekendPage::new(w.clone(), links.clone()).render().unwrap();
            assert!(html.contains("Powered by Coingecko API"));
            assert!(html.contains("NVDAX"));
            if w.is_scored() {
                assert!(html.contains("Monday Scorecard"));
                assert!(html.contains("backtested"));
                assert!(html.contains("<svg"));
            } else {
                assert!(html.contains("Sunday Forecast"));
                assert!(html.contains("Sample data"));
            }
        }
        let card = ScorecardPage::new(&ws).render().unwrap();
        assert!(card.contains("Holdout"));
        assert!(
            !card.contains("2026-12-04"),
            "sample weekends stay off the scorecard"
        );
        MethodologyPage::default().render().unwrap();
        let stock = StockHistory::from_weekends(&ws, "NVDAX").unwrap();
        let html = StockPage::new(stock).render().unwrap();
        assert!(html.contains("NVIDIA xStock") && html.contains("<svg"));
        assert!(
            !html.contains("2026-12-04"),
            "sample weekends stay off stock pages"
        );
        let welcome = WelcomePage::default().render().unwrap();
        assert!(welcome.contains("No forecast has been published yet"));
        assert!(welcome.contains("Powered by Coingecko API"));
    }

    #[test]
    fn probe_escapes_errors() {
        let err = ProbePage {
            probe: Err("<boom>".into()),
        }
        .render()
        .unwrap();
        assert!(err.contains("&#60;boom&#62;") || err.contains("&lt;boom&gt;"));
    }
}
