//! Number and time formatting for the pages. Called from templates.

use std::borrow::Borrow;

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::America::New_York;

/// Signed percent with two decimals: +6.90%, −0.39% (true minus sign).
pub fn pct(x: impl Borrow<f64>) -> String {
    let p = *x.borrow() * 100.0;
    // A broken candle can give +114,878%: drop decimals and group the digits so
    // it reads as the outlier it is instead of as a long run of figures.
    if p.abs() >= 1000.0 {
        let s = group(&format!("{:.0}", p.abs()));
        return if p < 0.0 {
            format!("\u{2212}{s}%")
        } else {
            format!("+{s}%")
        };
    }
    signed(p, 2) + "%"
}

pub fn opct(x: impl Borrow<Option<f64>>) -> String {
    let x = x.borrow();
    x.as_ref().map(pct).unwrap_or_else(|| "–".into())
}

/// Unsigned percent with one decimal, for rates: 71.4%.
pub fn rate(x: impl Borrow<Option<f64>>) -> String {
    let x = x.borrow();
    x.map(|x| format!("{:.1}%", x * 100.0))
        .unwrap_or_else(|| "–".into())
}

/// Skill as a signed number with two decimals: +0.42, −0.13.
pub fn skill(x: impl Borrow<Option<f64>>) -> String {
    let x = x.borrow();
    x.map(|x| signed(x, 2)).unwrap_or_else(|| "–".into())
}

/// A token price in USD with precision that suits its size.
pub fn usd(x: impl Borrow<f64>) -> String {
    let x = *x.borrow();
    let d = if x >= 1.0 { 2 } else { 4 };
    let s = format!("{:.*}", d, x);
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let grouped = group(int);
    if frac.is_empty() {
        grouped
    } else {
        format!("{grouped}.{frac}")
    }
}

pub fn ousd(x: impl Borrow<Option<f64>>) -> String {
    let x = x.borrow();
    x.as_ref().map(usd).unwrap_or_else(|| "–".into())
}

/// CSS class for the sign of a move.
pub fn sign_class(x: impl Borrow<Option<f64>>) -> &'static str {
    let x = x.borrow();
    match x {
        Some(x) if *x > 0.0 => "up",
        Some(x) if *x < 0.0 => "down",
        Some(_) => "flat",
        None => "muted",
    }
}

pub fn sign_class_of(x: impl Borrow<f64>) -> &'static str {
    sign_class(Some(*x.borrow()))
}

/// "Sun 22 Nov 2026, 8:00 pm ET"
pub fn et(t: impl Borrow<DateTime<Utc>>) -> String {
    let t = t.borrow();
    let t = t.with_timezone(&New_York);
    let ampm = t.format("%-I:%M %P").to_string();
    format!("{}, {} ET", t.format("%a %-d %b %Y"), ampm)
}

pub fn oet(t: impl Borrow<Option<DateTime<Utc>>>) -> String {
    let t = t.borrow();
    t.as_ref().map(et).unwrap_or_else(|| "–".into())
}

/// "Fri 4 Dec 16:00 ET": a step on the weekend's timeline (24-hour, no year).
pub fn step(t: impl Borrow<DateTime<Utc>>) -> String {
    let t = t.borrow().with_timezone(&New_York);
    format!("{} ET", t.format("%a %-d %b %H:%M"))
}

/// Inline style for a move bar's fill on a fixed ±10% scale: half the track
/// is 10%, anything larger fills to the end. Anchored at the centre.
pub fn bar_fill(x: impl Borrow<f64>) -> String {
    let x = *x.borrow();
    if !x.is_finite() {
        return "width:0".into();
    }
    let w = (x.abs() / 0.10).min(1.0) * 50.0;
    let side = if x < 0.0 { "right" } else { "left" };
    format!("{side}:50%;width:{w:.1}%")
}

/// "Fri 20 Nov 2026"
pub fn day(d: impl Borrow<NaiveDate>) -> String {
    let d = d.borrow();
    d.format("%a %-d %b %Y").to_string()
}

/// "9 Oct 2026": a date inside a sentence or a chart title.
pub fn date(d: impl Borrow<NaiveDate>) -> String {
    d.borrow().format("%-d %b %Y").to_string()
}

/// The title of a weekend's chart, in the SVG and in the embed snippet's alt.
pub fn weekend_chart_title(d: impl Borrow<NaiveDate>) -> String {
    format!(
        "Weekend Wall Street: weekend of {}, forecast against outcome",
        date(d)
    )
}

/// Thousands separators for a string of digits.
fn group(int: &str) -> String {
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    grouped
}

fn signed(x: f64, decimals: usize) -> String {
    let s = format!("{:.*}", decimals, x.abs());
    // Don't print −0.00.
    if s.chars().all(|c| c == '0' || c == '.') {
        return s;
    }
    if x < 0.0 {
        format!("\u{2212}{s}")
    } else {
        format!("+{s}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(pct(0.069), "+6.90%");
        assert_eq!(pct(-0.0039), "\u{2212}0.39%");
        assert_eq!(pct(-0.00001), "0.00%");
        assert_eq!(pct(1148.78), "+114,878%");
        assert_eq!(pct(-12.5), "\u{2212}1,250%");
        assert_eq!(usd(1342.95), "1,342.95");
        assert_eq!(usd(0.5812), "0.5812");
        assert_eq!(rate(Some(0.714)), "71.4%");
        let t: DateTime<Utc> = "2026-11-23T01:00:00Z".parse().unwrap();
        assert_eq!(et(t), "Sun 22 Nov 2026, 8:00 pm ET");
        assert_eq!(step(t), "Sun 22 Nov 20:00 ET");
        assert_eq!(bar_fill(0.05), "left:50%;width:25.0%");
        assert_eq!(bar_fill(-0.2), "right:50%;width:50.0%");
    }
}
