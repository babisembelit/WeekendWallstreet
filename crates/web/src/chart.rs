//! SVG charts, written by hand so the Worker build needs no font stack.
//! Every chart draws its CoinGecko attribution inside the SVG (P-4, N-7), so the
//! same file can be embedded elsewhere and keep it.

use std::fmt::Write;

use crate::model::Row;

const W: f64 = 640.0;
const H: f64 = 440.0;
const PAD_L: f64 = 64.0;
const PAD_R: f64 = 20.0;
const PAD_T: f64 = 20.0;
const PAD_B: f64 = 64.0;
/// The scale never goes past ±50%. A broken candle can put ĝ at +100,000%
/// (Noise rows); it would flatten every other dot, so it is pinned to the edge
/// as a hollow ring and its true value stays in the tooltip and the table.
const MAX_LIM: f64 = 0.5;

/// Forecast ĝ (x) against outcome g (y) for every scored row, with the y = x
/// line (a perfect forecast) and y = 0 (the naive guess). One dot per stock.
pub fn forecast_vs_outcome(rows: &[Row], title: &str) -> String {
    named_forecast_vs_outcome(rows.iter().map(|r| (r.symbol.clone(), r)), title)
}

/// The same chart with each dot named by the caller (e.g. by weekend, on a
/// stock's page).
pub fn named_forecast_vs_outcome<'a>(
    rows: impl Iterator<Item = (String, &'a Row)>,
    title: &str,
) -> String {
    let pts: Vec<(String, &Row, f64, f64)> = rows
        .filter_map(|(name, r)| Some((name, r, r.implied_gap, r.actual_gap?)))
        .collect();
    // Symmetric domain around 0, rounded up to a whole tick: 5% steps, or 10%
    // past ±20%. At least ±5%.
    let max = pts
        .iter()
        .map(|(_, _, x, y)| x.abs().max(y.abs()))
        .fold(0.0_f64, f64::max);
    let step = if max > 0.2 { 0.10 } else { 0.05 };
    let lim = ((max / step).ceil().max(1.0) * step).min(MAX_LIM);
    let clamp = |v: f64| v.clamp(-lim, lim);
    let pw = W - PAD_L - PAD_R;
    let ph = H - PAD_T - PAD_B;
    let sx = |x: f64| PAD_L + (x + lim) / (2.0 * lim) * pw;
    let sy = |y: f64| PAD_T + (lim - y) / (2.0 * lim) * ph;

    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" role="img" aria-labelledby="chart-title" class="chart" font-family="ui-sans-serif, system-ui, sans-serif" font-size="12">"#
    );
    let _ = write!(s, r#"<title id="chart-title">{}</title>"#, esc(title));

    let n = (lim / step).round() as i64;
    for i in -n..=n {
        let v = i as f64 * step;
        let (x, y) = (sx(v), sy(v));
        let cls = if i == 0 { "axis" } else { "grid" };
        let _ = write!(
            s,
            r#"<line class="{cls}" x1="{x:.1}" y1="{PAD_T}" x2="{x:.1}" y2="{:.1}"/><line class="{cls}" x1="{PAD_L}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}"/>"#,
            H - PAD_B,
            W - PAD_R
        );
        let label = format!("{:+.0}%", v * 100.0).replace('-', "\u{2212}");
        let _ = write!(
            s,
            r#"<text class="tick x" x="{x:.1}" y="{:.1}" text-anchor="middle">{label}</text><text class="tick y" x="{:.1}" y="{:.1}" text-anchor="end">{label}</text>"#,
            H - PAD_B + 16.0,
            PAD_L - 6.0,
            y + 4.0
        );
    }
    // y = x: where a perfect forecast lands.
    let _ = write!(
        s,
        r#"<line class="ideal" x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/>"#,
        sx(-lim),
        sy(-lim),
        sx(lim),
        sy(lim)
    );
    let mut off_scale = 0;
    for (name, r, x, y) in &pts {
        let off = x.abs() > lim || y.abs() > lim;
        off_scale += usize::from(off);
        let _ = write!(
            s,
            r#"<circle class="dot {}{}" cx="{:.1}" cy="{:.1}" r="4.5"><title>{}: forecast {:+.2}%, re-pegged {:+.2}%{}</title></circle>"#,
            esc(&r.label),
            if off { " off" } else { "" },
            sx(clamp(*x)),
            sy(clamp(*y)),
            esc(name),
            x * 100.0,
            y * 100.0,
            if off { " (off the scale)" } else { "" }
        );
    }
    if off_scale > 0 {
        let _ = write!(
            s,
            r#"<text class="attribution" x="{:.1}" y="{:.1}">{off_scale} off the scale, pinned to the edge (hollow)</text>"#,
            PAD_L + 6.0,
            PAD_T + 14.0
        );
    }
    let _ = write!(
        s,
        r#"<text class="axis-label" x="{:.1}" y="{:.1}" text-anchor="middle">Weekend move on Solana, ĝ (forecast)</text>"#,
        PAD_L + pw / 2.0,
        H - PAD_B + 36.0
    );
    let _ = write!(
        s,
        r#"<text class="axis-label" transform="translate(16 {:.1}) rotate(-90)" text-anchor="middle">Where the token re-pegged, g</text>"#,
        PAD_T + ph / 2.0
    );
    let _ = write!(
        s,
        r#"<a href="https://www.coingecko.com/en/api/"><text class="attribution" x="{:.1}" y="{:.1}" text-anchor="end">Powered by Coingecko API · On-chain data provided by GeckoTerminal</text></a></svg>"#,
        W - PAD_R,
        H - 8.0
    );
    s
}

/// Colours written into the SVG itself, for use outside the site's
/// stylesheet (`/embed/...` routes). Light theme only.
const STANDALONE_STYLE: &str = "<style>\
.grid{stroke:#f0f0ee;stroke-width:1}\
.axis{stroke:#d4d4d0;stroke-width:1.5}\
.ideal{stroke:#5b616e;stroke-width:1;stroke-dasharray:4 4;fill:none}\
.tick,.axis-label,.attribution{fill:#5b616e}\
.axis-label{font-size:13px}\
.attribution{font-size:11px}\
.dot{stroke:#ffffff;stroke-width:1.5}\
.dot.signal{fill:#0b6646}\
.dot.mixed{fill:#8a5a00}\
.dot.noise{fill:#5b616e;opacity:.55}\
.dot.off{fill:none;stroke:#5b616e;opacity:1}\
</style>";

/// Makes a chart from this module self-contained: its own colours and a
/// white background.
pub fn standalone(svg: &str) -> String {
    let Some(end) = svg.find('>') else {
        return svg.to_string();
    };
    let (open, rest) = svg.split_at(end);
    format!(
        r##"{open}>{STANDALONE_STYLE}<rect x="0" y="0" width="{W}" height="{H}" fill="#ffffff"/>{}"##,
        &rest[1..]
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_one_dot_per_scored_row_and_attribution() {
        let r = |sym: &str, g: Option<f64>| Row {
            symbol: sym.into(),
            ticker: sym.into(),
            name: sym.into(),
            label: "signal".into(),
            t_f: 1.0,
            t_s: 1.0,
            implied_gap: 0.03,
            failed_gates: None,
            t_m: None,
            actual_gap: g,
            hit: None,
            abs_error: None,
            naive_abs_error: None,
            exact: None,
        };
        let svg = forecast_vs_outcome(&[r("A<", Some(0.33)), r("B", None)], "t");
        assert_eq!(svg.matches("<circle").count(), 1);
        assert!(svg.contains("A&lt;"));
        assert!(svg.contains("Powered by Coingecko API"));
        assert!(svg.contains("+40%"), "domain rounds up to 40%");
    }

    #[test]
    fn broken_candle_is_pinned_not_rescaled() {
        let r = |sym: &str, gh: f64| Row {
            symbol: sym.into(),
            ticker: sym.into(),
            name: sym.into(),
            label: "noise".into(),
            t_f: 1.0,
            t_s: 1.0,
            implied_gap: gh,
            failed_gates: None,
            t_m: None,
            actual_gap: Some(0.02),
            hit: None,
            abs_error: None,
            naive_abs_error: None,
            exact: None,
        };
        let svg = forecast_vs_outcome(&[r("GSX", 1148.78), r("B", 0.03)], "t");
        assert!(
            svg.contains("+50%") && !svg.contains("+60%"),
            "scale capped at 50%"
        );
        assert_eq!(svg.matches("dot noise off").count(), 1);
        assert!(
            svg.contains("+114878.00%"),
            "true value kept in the tooltip"
        );
        assert!(svg.contains("1 off the scale"));
    }
}
