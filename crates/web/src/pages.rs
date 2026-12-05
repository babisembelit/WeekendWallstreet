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
