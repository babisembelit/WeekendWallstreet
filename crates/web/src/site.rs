//! Turns loaded data into Axum responses. Shared by the Worker and the native
//! preview server, so both serve exactly the same pages and JSON.

use askama::Template;
use axum::{
    http::{header, StatusCode},
    response::{Html, IntoResponse, Json, Response},
};
use serde::Serialize;

use crate::model::{self, StockHistory, Summary, Weekend};
use crate::pages::{
    MessagePage, MethodologyPage, ScorecardPage, StockPage, WeekendLink, WeekendPage, WelcomePage,
    STYLE_CSS,
};

pub type Loaded<T> = Result<T, String>;

/// Browsers may keep a good page or JSON answer this long. The data changes a
/// few times a week (Monday forecast and scoring), so two minutes is harmless
/// and makes going back and forth between pages instant.
pub const BROWSER_CACHE: &str = "public, max-age=120";

pub fn page<T: Template>(status: StatusCode, t: &T) -> Response {
    match t.render() {
        Ok(html) if status == StatusCode::OK => {
            (status, [(header::CACHE_CONTROL, BROWSER_CACHE)], Html(html)).into_response()
        }
        Ok(html) => (status, Html(html)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "text/plain")],
            format!("template error: {e}"),
        )
            .into_response(),
    }
}

fn unavailable(e: &str) -> Response {
    page(
        StatusCode::SERVICE_UNAVAILABLE,
        &MessagePage::new(
            "Data is unavailable",
            format!("The database could not be read. Try again shortly. ({e})"),
        ),
    )
}

/// `/` and `/weekends/{date}`. `weekend` is None when there is no such weekend.
pub fn weekend(links: Loaded<Vec<WeekendLink>>, weekend: Loaded<Option<Weekend>>) -> Response {
    match (links, weekend) {
        (Ok(links), Ok(Some(w))) => page(StatusCode::OK, &WeekendPage::new(w, links)),
        (Ok(links), Ok(None)) if links.is_empty() => page(StatusCode::OK, &WelcomePage::default()),
        (Ok(_), Ok(None)) => not_found(),
        (Err(e), _) | (_, Err(e)) => unavailable(&e),
    }
}

/// A plausible token symbol (letters, digits, dot), so junk paths 404 without a query.
pub fn valid_symbol(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
}

/// `/stocks/{symbol}`: `weekends` each hold this stock's row.
pub fn stock(symbol: &str, weekends: Loaded<Vec<Weekend>>) -> Response {
    match weekends.map(|ws| StockHistory::from_weekends(&ws, symbol)) {
        Ok(Some(h)) => page(StatusCode::OK, &StockPage::new(h)),
        Ok(None) => not_found(),
        Err(e) => unavailable(&e),
    }
}

/// `/api/stocks/{symbol}`
pub fn api_stock(symbol: &str, weekends: Loaded<Vec<Weekend>>) -> Response {
    match weekends.map(|ws| StockHistory::from_weekends(&ws, symbol)) {
        Ok(Some(h)) => {
            let body = serde_json::json!({
                "symbol": h.symbol,
                "ticker": h.ticker,
                "name": h.name,
                "periods": h.periods().iter().map(|p| serde_json::json!({
                    "period": p.period,
                    "signal_weekends": p.signal_weekends,
                    "summary": ApiSummary::from(p.all.clone()),
                })).collect::<Vec<_>>(),
                "weekends": h.entries,
                "source": SOURCE,
            });
            (
                [
                    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
                    (header::CACHE_CONTROL, BROWSER_CACHE),
                ],
                Json(body),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "no such stock"})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

/// `{name}.svg` → `name`, for routes like `/embed/weekends/{file}`.
pub fn strip_ext<'a>(file: &'a str, ext: &str) -> Option<&'a str> {
    file.strip_suffix(ext)
}

fn svg_response(svg: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=600"),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        ],
        svg,
    )
        .into_response()
}

fn svg_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain")],
        "no chart for this address",
    )
        .into_response()
}

/// `/embed/weekends/{date}.svg`: the weekend's chart on its own, self-styled,
/// attribution drawn in (P-13). 404 until the weekend is scored.
pub fn embed_weekend(weekend: Loaded<Option<Weekend>>) -> Response {
    match weekend {
        Ok(Some(w)) if w.is_scored() => svg_response(crate::chart::standalone(
            &crate::chart::forecast_vs_outcome(
                &w.rows,
                &format!(
                    "Weekend Wall Street: forecast against outcome, weekend of {}",
                    w.friday_date
                ),
            ),
        )),
        Ok(_) => svg_not_found(),
        Err(e) => unavailable(&e),
    }
}

/// `/embed/stocks/{symbol}.svg`: one stock's chart across every weekend (P-13).
pub fn embed_stock(symbol: &str, weekends: Loaded<Vec<Weekend>>) -> Response {
    match weekends.map(|ws| StockHistory::from_weekends(&ws, symbol)) {
        Ok(Some(h)) if h.entries.iter().any(|e| e.row.is_scored()) => svg_response(
            crate::chart::standalone(&crate::chart::named_forecast_vs_outcome(
                h.entries
                    .iter()
                    .map(|e| (e.friday_date.to_string(), &e.row)),
                &format!("Weekend Wall Street: {} forecast against outcome", h.symbol),
            )),
        ),
        Ok(_) => svg_not_found(),
        Err(e) => unavailable(&e),
    }
}

/// `/scorecard`
pub fn scorecard(weekends: Loaded<Vec<Weekend>>) -> Response {
    match weekends {
        Ok(ws) => page(StatusCode::OK, &ScorecardPage::new(&ws)),
        Err(e) => unavailable(&e),
    }
}

pub fn methodology() -> Response {
    page(StatusCode::OK, &MethodologyPage::default())
}

pub fn not_found() -> Response {
    page(
        StatusCode::NOT_FOUND,
        &MessagePage::new("Not found", "There is no page or weekend at this address."),
    )
}

pub fn style() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        STYLE_CSS,
    )
        .into_response()
}

/// The JSON API's view of one weekend: the rows plus the same aggregates the page shows.
#[derive(Serialize)]
pub struct ApiWeekend {
    pub period: &'static str,
    pub state: &'static str,
    #[serde(flatten)]
    pub weekend: Weekend,
    pub summary: ApiSummary,
    pub signal_summary: ApiSummary,
    pub source: &'static str,
}

#[derive(Serialize)]
pub struct ApiSummary {
    #[serde(flatten)]
    pub totals: Summary,
    pub skill: Option<f64>,
    pub direction_accuracy: Option<f64>,
}

impl From<Summary> for ApiSummary {
    fn from(s: Summary) -> Self {
        ApiSummary {
            skill: s.skill(),
            direction_accuracy: s.direction_accuracy(),
            totals: s,
        }
    }
}

pub const SOURCE: &str = "Powered by Coingecko API (https://www.coingecko.com/en/api/). On-chain data provided by GeckoTerminal.";

/// `/api/weekends/latest` and `/api/weekends/{date}`
pub fn api_weekend(weekend: Loaded<Option<Weekend>>) -> Response {
    match weekend {
        Ok(Some(w)) => {
            let body = ApiWeekend {
                period: w.period().as_str(),
                state: if w.is_scored() { "scored" } else { "forecast" },
                summary: w.summary().into(),
                signal_summary: w.signal_summary().into(),
                source: SOURCE,
                weekend: w,
            };
            (
                [
                    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
                    (header::CACHE_CONTROL, BROWSER_CACHE),
                ],
                Json(body),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "no such weekend"})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

/// Latest of an in-memory list (the preview file).
pub fn latest_of(ws: &[Weekend]) -> Option<Weekend> {
    model::latest(ws).cloned()
}
