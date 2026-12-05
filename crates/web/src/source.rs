//! Where the pages' data comes from: Neon (Worker and preview server) or the
//! preview file. Both produce the same `model::Weekend` values.
//!
//! Queries go through `query_typed` only: named prepared statements fail
//! through Hyperdrive's pool ("unexpected message from server"). Numbers come
//! back as float8 and times as ISO text, so the Worker build needs no chrono or
//! Decimal support in tokio-postgres.

use serde::Deserialize;

use crate::model::Weekend;

#[derive(Deserialize)]
struct PreviewFile {
    weekends: Vec<Weekend>,
}

/// Parses `fixtures/preview.json` (or any file of the same shape).
pub fn from_json(text: &str) -> Result<Vec<Weekend>, serde_json::Error> {
    Ok(serde_json::from_str::<PreviewFile>(text)?.weekends)
}

#[cfg(any(target_arch = "wasm32", feature = "preview"))]
pub use pg::*;

#[cfg(any(target_arch = "wasm32", feature = "preview"))]
mod pg {
    use chrono::{DateTime, NaiveDate, Utc};
    use tokio_postgres::{types::Type, Client};

    use crate::model::{Anchor, Exact, Row, Weekend};
    use crate::pages::WeekendLink;

    /// Per weekend, the forecasts shown: live if there are any, else backtest.
    const PICK: &str = "with pick as (
            select distinct on (weekend_id) weekend_id, kind
            from forecasts
            order by weekend_id, (kind = 'live') desc
        )";

    fn iso(col: &str) -> String {
        format!(r#"to_char({col} at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')"#)
    }

    /// Every weekend with forecasts, newest first.
    pub async fn weekend_links(client: &Client) -> Result<Vec<WeekendLink>, String> {
        let sql = format!(
            "{PICK}
             select w.friday_date::text, p.kind,
                    exists (select 1 from results r join forecasts f on f.id = r.forecast_id
                            where f.weekend_id = w.id and f.kind = p.kind)
             from pick p join weekends w on w.id = p.weekend_id
             order by w.friday_date desc"
        );
        let rows = client
            .query_typed(&sql, &[])
            .await
            .map_err(|e| e.to_string())?;
        rows.iter()
            .map(|r| {
                Ok(WeekendLink {
                    friday_date: date(r.get(0))?,
                    kind: r.get(1),
                    scored: r.get(2),
                })
            })
            .collect()
    }

    /// One weekend (`Some(date)`) or all of them (`None`), newest first.
    pub async fn weekends(
        client: &Client,
        friday_date: Option<NaiveDate>,
    ) -> Result<Vec<Weekend>, String> {
        load(
            client,
            "$1::text is null or w.friday_date = $1::text::date",
            friday_date.map(|d| d.to_string()),
        )
        .await
    }

    /// The newest weekend, without first loading the list of weekends.
    pub async fn latest(client: &Client) -> Result<Vec<Weekend>, String> {
        load(
            client,
            "$1::text is null and w.friday_date = (select max(w2.friday_date)
                 from pick p2 join weekends w2 on w2.id = p2.weekend_id)",
            None,
        )
        .await
    }

    /// Every weekend that has a forecast for one stock (symbol, any case),
    /// each holding just that stock's row. Newest first.
    pub async fn stock_weekends(client: &Client, symbol: &str) -> Result<Vec<Weekend>, String> {
        load(
            client,
            "upper(s.symbol) = upper($1::text)",
            Some(symbol.to_string()),
        )
        .await
    }

    /// Forecast rows (with results) matching `filter`, a condition on `w` and
    /// `s` with one text parameter `$1`, grouped into weekends.
    async fn load(
        client: &Client,
        filter: &str,
        param: Option<String>,
    ) -> Result<Vec<Weekend>, String> {
        let sql = format!(
            "{PICK}
             select w.friday_date::text, f.kind, {close}, {cutoff}, {open}, {tm}, {published},
                    s.symbol, s.ticker, s.name, f.label,
                    f.t_f::float8, f.t_s::float8, f.implied_gap::float8,
                    case when f.trust -> 'result' ? 'failed'
                         then array(select jsonb_array_elements_text(f.trust -> 'result' -> 'failed'))
                    end,
                    r.t_m::float8, r.actual_gap::float8, r.hit,
                    r.abs_error::float8, r.naive_abs_error::float8,
                    f.t_f::text, f.t_s::text, f.implied_gap::text,
                    a.scheme, a.hash, a.memo, a.cluster, a.signature, {anchored}
             from pick p
             join weekends w on w.id = p.weekend_id
             join forecasts f on f.weekend_id = p.weekend_id and f.kind = p.kind
             join stocks s on s.id = f.stock_id
             left join results r on r.forecast_id = f.id
             left join forecast_anchors a on a.weekend_id = p.weekend_id and p.kind = 'live'
             where {filter}
             order by w.friday_date desc, s.symbol",
            close = iso("w.friday_close_at"),
            cutoff = iso("w.cutoff_at"),
            open = iso("w.monday_open_at"),
            tm = iso("w.t_m_at"),
            published = iso("f.published_at"),
            anchored = iso("a.anchored_at"),
        );
        let rows = client
            .query_typed(&sql, &[(&param, Type::TEXT)])
            .await
            .map_err(|e| e.to_string())?;

        let mut out: Vec<Weekend> = Vec::new();
        for r in &rows {
            let d = date(r.get(0))?;
            if out.last().map(|w| w.friday_date) != Some(d) {
                out.push(Weekend {
                    friday_date: d,
                    kind: r.get(1),
                    sample: false,
                    friday_close_at: ts(r.get(2))?,
                    cutoff_at: ts(r.get(3))?,
                    monday_open_at: ts(r.get(4))?,
                    t_m_at: r.get::<_, Option<String>>(5).map(ts).transpose()?,
                    published_at: r.get::<_, Option<String>>(6).map(ts).transpose()?,
                    anchor: match (
                        text(r, 23),
                        text(r, 24),
                        text(r, 25),
                        text(r, 26),
                        text(r, 27),
                        text(r, 28),
                    ) {
                        (
                            Some(scheme),
                            Some(hash),
                            Some(memo),
                            Some(cluster),
                            Some(signature),
                            Some(at),
                        ) => Some(Anchor {
                            scheme,
                            hash,
                            memo,
                            cluster,
                            signature,
                            anchored_at: ts(at)?,
                        }),
                        _ => None,
                    },
                    rows: Vec::new(),
                });
            }
            let w = out.last_mut().expect("pushed above");
            w.rows.push(Row {
                symbol: r.get(7),
                ticker: r.get(8),
                name: r.get(9),
                label: r.get(10),
                t_f: r.get::<_, Option<f64>>(11).unwrap_or(f64::NAN),
                t_s: r.get::<_, Option<f64>>(12).unwrap_or(f64::NAN),
                implied_gap: r.get::<_, Option<f64>>(13).unwrap_or(f64::NAN),
                failed_gates: r.get(14),
                t_m: r.get(15),
                actual_gap: r.get(16),
                hit: r.get(17),
                abs_error: r.get(18),
                naive_abs_error: r.get(19),
                exact: match (text(r, 20), text(r, 21), text(r, 22)) {
                    (Some(t_f), Some(t_s), Some(implied_gap)) => Some(Exact {
                        t_f,
                        t_s,
                        implied_gap,
                    }),
                    _ => None,
                },
            });
        }
        Ok(out)
    }

    fn text(r: &tokio_postgres::Row, i: usize) -> Option<String> {
        r.get(i)
    }

    fn date(s: String) -> Result<NaiveDate, String> {
        s.parse().map_err(|e| format!("bad date {s:?}: {e}"))
    }

    fn ts(s: String) -> Result<DateTime<Utc>, String> {
        s.parse().map_err(|e| format!("bad timestamp {s:?}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_file_parses() {
        let ws = super::from_json(include_str!("../fixtures/preview.json")).unwrap();
        assert_eq!(ws.len(), 2);
        assert!(ws.iter().any(|w| w.sample && !w.is_scored()));
        assert!(ws.iter().any(|w| !w.sample && w.is_scored()));
    }
}
