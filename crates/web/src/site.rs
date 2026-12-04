//! Turns loaded data into Axum responses. Shared by the Worker and the native
//! preview server, so both serve exactly the same pages and JSON.

use askama::Template;
use axum::{
    http::{header, StatusCode},
    response::{Html, IntoResponse, Json, Response},
};
use serde::Serialize;

use crate::model::{self, Summary, Weekend};
use crate::pages::{
    MessagePage, MethodologyPage, ScorecardPage, WeekendLink, WeekendPage, STYLE_CSS,
};

pub type Loaded<T> = Result<T, String>;

pub fn page<T: Template>(status: StatusCode, t: &T) -> Response {
    match t.render() {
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
        (Ok(links), Ok(None)) if links.is_empty() => page(
            StatusCode::OK,
            &MessagePage::new(
                "No forecasts yet",
                "The first live forecast is frozen at the Sunday 8 pm ET cutoff.",
            ),
        ),
        (Ok(_), Ok(None)) => not_found(),
        (Err(e), _) | (_, Err(e)) => unavailable(&e),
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
            ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")], Json(body)).into_response()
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
