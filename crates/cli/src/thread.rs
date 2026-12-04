//! `wws thread`: a draft X thread for one live weekend, from the frozen
//! forecast (Sunday) and, once scored, the Monday check. Draft only: it is
//! printed for a person to post by hand; nothing is posted (Q-18).
//!
//! Every post fits 280 characters (URLs counted in full), the thread credits
//! CoinGecko and links to the weekend page, misses are listed, Noise is
//! labelled as not a call, and the holdout caveat is stated.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use wws_core::split;
use wws_db::live::{self, LiveView, LiveWeekend};
use wws_db::Client;

use crate::solana;

pub const DEFAULT_SITE: &str = "https://app.weekendwallstreet.workers.dev";
const LIMIT: usize = 280;
/// Room for the " 10/12" numbering.
const NUMBERING: usize = 7;

/// `NVDAX` -> `NVDAx`, the issuer's spelling.
fn token(symbol: &str) -> String {
    match symbol.strip_suffix('X') {
        Some(base) => format!("{base}x"),
        None => symbol.to_string(),
    }
}

fn pct(d: Decimal) -> String {
    let x = (d * Decimal::from(100)).round_dp(1);
    if x.is_sign_negative() && !x.is_zero() {
        format!("−{}%", x.abs())
    } else {
        format!("+{x}%")
    }
}

fn len(s: &str) -> usize {
    s.chars().count()
}

/// Packs lines under a header into as few posts as fit, repeating the header
/// with "(cont.)" on later posts.
fn pack(header: &str, lines: &[String]) -> Vec<String> {
    let max = LIMIT - NUMBERING;
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for l in lines {
        if let Some(c) = &cur {
            if len(c) + 1 + len(l) > max {
                out.push(cur.take().unwrap());
            }
        }
        let c = cur.get_or_insert_with(|| {
            if out.is_empty() {
                header.to_string()
            } else {
                format!("{header} (cont.)")
            }
        });
        c.push('\n');
        c.push_str(l);
    }
    out.extend(cur);
    out
}

fn number(posts: Vec<String>) -> Vec<String> {
    let n = posts.len();
    posts
        .into_iter()
        .enumerate()
        .map(|(i, p)| format!("{p} {}/{n}", i + 1))
        .collect()
}

struct Tally {
    n: usize,
    skill: Option<Decimal>,
    hits: usize,
    directional: usize,
}

fn tally<'a>(rows: impl Iterator<Item = &'a LiveView>) -> Tally {
    let (mut n, mut hits, mut directional) = (0, 0, 0);
    let (mut err, mut naive) = (Decimal::ZERO, Decimal::ZERO);
    for r in rows {
        let (Some(e), Some(z)) = (r.abs_error, r.naive_abs_error) else {
            continue;
        };
        n += 1;
        err += e;
        naive += z;
        if let Some(h) = r.hit {
            directional += 1;
            hits += usize::from(h);
        }
    }
    Tally {
        n,
        skill: (!naive.is_zero()).then(|| (Decimal::ONE - err / naive).round_dp(3)),
        hits,
        directional,
    }
}

pub struct Holdout {
    pub n: i64,
    pub skill: Option<Decimal>,
    pub hits: i64,
    pub directional: i64,
}

pub struct Thread {
    pub forecast: Vec<String>,
    pub monday: Option<Vec<String>>,
}

pub fn build(
    w: &LiveWeekend,
    site: &str,
    holdout: &Holdout,
    anchor: Option<&live::Anchor>,
) -> Thread {
    let url = format!("{}/weekends/{}", site.trim_end_matches('/'), w.friday_date);
    let monday = w.monday_session.format("%a %-d %b");
    let signal: Vec<&LiveView> = w.rows.iter().filter(|r| r.label == "signal").collect();
    let noise: Vec<&LiveView> = w.rows.iter().filter(|r| r.label != "signal").collect();

    // Sunday.
    let mut sun = vec![format!(
        "Where will US stocks reopen {monday}? xStocks tokens trade on Solana all weekend, \
         so their move since Friday's close is a forecast.\n\nFrozen Sunday 8pm ET: {} stocks, \
         {} with enough trading to count as Signal. 🧵\n{url}",
        w.rows.len(),
        signal.len()
    )];
    let mut by_move = signal.clone();
    by_move.sort_by_key(|r| std::cmp::Reverse(r.gap));
    let lines: Vec<String> = by_move
        .iter()
        .map(|r| format!("{} {}", token(&r.symbol), pct(r.gap)))
        .collect();
    sun.extend(pack("Signal: token move since Friday's close", &lines));
    if !noise.is_empty() {
        let names: Vec<String> = noise.iter().map(|r| token(&r.symbol)).collect();
        sun.extend(pack(
            &format!(
                "Noise, not a call ({}): too little or too messy weekend trading",
                noise.len()
            ),
            &[names.join(", ")],
        ));
    }
    let hold = match holdout.skill {
        Some(s) if holdout.directional > 0 => format!(
            "How much to trust this: on a 5-month holdout, Signal forecasts cut the error of \
             \"opens where it closed\" by {}% and got the direction right {}% of {} times. \
             Noise did about as well, so the label is not proof.",
            (s * Decimal::from(100)).round_dp(0),
            (Decimal::from(holdout.hits) * Decimal::from(100) / Decimal::from(holdout.directional))
                .round_dp(0),
            holdout.directional
        ),
        _ => "No backtest yet: treat these as untested.".to_string(),
    };
    sun.push(format!("{hold} Not advice.\n\nPowered by Coingecko API"));
    if let Some(a) = anchor {
        sun.push(format!(
            "This forecast's SHA-256 fingerprint is on Solana, sent before the open, so it \
             can't be edited after the fact:\n{}",
            solana::explorer_url(&a.signature, &a.cluster)
        ));
    }

    // Monday, once any forecast is scored.
    let scored: Vec<&LiveView> = w.rows.iter().filter(|r| r.abs_error.is_some()).collect();
    let monday_posts = (!scored.is_empty()).then(|| {
        let s = tally(signal.iter().copied());
        let all = tally(w.rows.iter());
        let skill = |t: &Tally| t.skill.map_or("n/a".to_string(), |x| format!("{x:+}"));
        let mut mon = vec![format!(
            "Monday check, {monday}: {} of {} forecasts scored on the token price at 11:00 ET.\n\n\
             Signal: direction right {}/{}, skill {} vs \"opens where it closed\".\n\
             All stocks: {}/{}, skill {}.\n{url}",
            all.n,
            w.rows.len(),
            s.hits,
            s.directional,
            skill(&s),
            all.hits,
            all.directional,
            skill(&all),
        )];
        let line = |r: &LiveView| {
            format!(
                "{} said {}, got {}",
                token(&r.symbol),
                pct(r.gap),
                r.actual_gap.map_or("-".into(), pct)
            )
        };
        let misses: Vec<String> = signal
            .iter()
            .filter(|r| r.hit == Some(false))
            .map(|r| line(r))
            .collect();
        let hits: Vec<String> = signal
            .iter()
            .filter(|r| r.hit == Some(true))
            .map(|r| line(r))
            .collect();
        if !misses.is_empty() {
            mon.extend(pack("Signal misses", &misses));
        }
        if !hits.is_empty() {
            mon.extend(pack("Signal hits", &hits));
        }
        let unscored: Vec<String> = w
            .rows
            .iter()
            .filter(|r| r.abs_error.is_none())
            .map(|r| token(&r.symbol))
            .collect();
        if !unscored.is_empty() {
            mon.extend(pack(
                "Not scored (no token trade after the open)",
                &[unscored.join(", ")],
            ));
        }
        mon.push(format!(
            "Moves under 0.25% count as no direction. Every number links back to the raw \
             CoinGecko responses. Not advice.\n\nPowered by Coingecko API\n{url}"
        ));
        number(mon)
    });
    Thread {
        forecast: number(sun),
        monday: monday_posts,
    }
}

pub async fn thread(client: &Client, weekend: NaiveDate, site: &str) -> Result<Thread> {
    let w = live::live_weekend(client, weekend)
        .await?
        .with_context(|| format!("weekend {weekend} has no live forecast"))?;
    let (n, skill, hits, directional) =
        live::holdout_signal(client, split::HOLDOUT_FROM, split::LIVE_FROM).await?;
    let anchor = live::anchor_for(client, w.id).await?;
    Ok(build(
        &w,
        site,
        &Holdout {
            n,
            skill,
            hits,
            directional,
        },
        anchor.as_ref(),
    ))
}

pub fn print_thread(t: &Thread) {
    let show = |title: &str, posts: &[String]| {
        println!(
            "===== {title} ({} posts, draft: post by hand) =====",
            posts.len()
        );
        for p in posts {
            println!("\n--- {} chars ---\n{p}", len(p));
        }
        println!();
    };
    show("Sunday forecast thread", &t.forecast);
    match &t.monday {
        Some(m) => show("Monday score thread", m),
        None => println!("(Monday thread: not scored yet)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn row(
        sym: &str,
        label: &str,
        gap: Decimal,
        actual: Option<Decimal>,
        hit: Option<bool>,
    ) -> LiveView {
        LiveView {
            symbol: sym.into(),
            label: label.into(),
            t_f: "1".into(),
            t_s: "1".into(),
            implied_gap: gap.to_string(),
            gap,
            failed: vec![],
            actual_gap: actual,
            hit,
            abs_error: actual.map(|a| (gap - a).abs()),
            naive_abs_error: actual.map(|a| a.abs()),
        }
    }

    #[test]
    fn posts_fit_and_say_the_hard_parts() {
        let mut rows = Vec::new();
        for i in 0..60 {
            let label = if i % 3 == 0 { "noise" } else { "signal" };
            let g = Decimal::new(i - 30, 3);
            let actual = (i % 7 != 0).then(|| Decimal::new(25 - i, 3));
            let hit = actual.map(|a| (a > Decimal::ZERO) == (g > Decimal::ZERO));
            rows.push(row(&format!("STOCK{i:02}X"), label, g, actual, hit));
        }
        let w = LiveWeekend {
            id: 1,
            friday_date: NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
            cutoff_at: chrono::Utc::now(),
            monday_session: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            status: "scored".into(),
            rows,
        };
        let h = Holdout {
            n: 413,
            skill: Some(dec!(0.078)),
            hits: 230,
            directional: 376,
        };
        let t = build(&w, DEFAULT_SITE, &h, None);
        let mon = t.monday.unwrap();
        for p in t.forecast.iter().chain(&mon) {
            assert!(len(p) <= LIMIT, "{} chars: {p}", len(p));
        }
        let sun = t.forecast.join("\n");
        assert!(sun.contains("Powered by Coingecko API"));
        assert!(sun.contains("Noise, not a call"));
        assert!(sun.contains("label is not proof"));
        assert!(sun.contains("/weekends/2026-12-04"));
        let m = mon.join("\n");
        assert!(m.contains("Signal misses"));
        assert!(m.contains("Not scored"));
        assert!(m.contains("Powered by Coingecko API"));
        assert_eq!(token("NVDAX"), "NVDAx");
        assert_eq!(pct(dec!(-0.0123)), "−1.2%");
    }
}
