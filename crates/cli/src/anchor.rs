//! `wws anchor`: proves a live forecast was not changed after the cutoff.
//! The frozen forecast is written as canonical text, hashed with SHA-256, and
//! the hash is sent to Solana in an SPL Memo transaction (P-13). Anyone can
//! rebuild the text from the site's API, hash it, and compare it with the
//! memo onchain. The forecast itself never depends on this step.
//!
//! Canonical text, scheme `wws-forecast-v1` (every line ends with `\n`):
//!
//! ```text
//! wws-forecast-v1
//! weekend=2026-12-04
//! cutoff_at=2026-12-07T01:00:00Z
//! AAPLX,signal,<t_f>,<t_s>,<implied_gap>
//! ...one line per live forecast, sorted by symbol
//! ```
//!
//! Prices are the stored numeric text, exactly as the API returns them.

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use sha2::{Digest, Sha256};
use wws_db::live::{self, Anchor, LiveWeekend};
use wws_db::Client;

use crate::solana::{self, Rpc};

pub const SCHEME: &str = "wws-forecast-v1";
/// Lamports kept back so a run never fails halfway for lack of fees.
const MIN_BALANCE: u64 = 20_000;

pub fn canonical(w: &LiveWeekend) -> String {
    let mut s = format!(
        "{SCHEME}\nweekend={}\ncutoff_at={}\n",
        w.friday_date,
        w.cutoff_at.format("%Y-%m-%dT%H:%M:%SZ")
    );
    let mut rows: Vec<_> = w.rows.iter().collect();
    rows.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    for r in rows {
        s.push_str(&format!(
            "{},{},{},{},{}\n",
            r.symbol, r.label, r.t_f, r.t_s, r.implied_gap
        ));
    }
    s
}

pub fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn memo_text(friday: NaiveDate, hash: &str) -> String {
    format!("Weekend Wall Street forecast {friday} {SCHEME} sha256:{hash}")
}

#[derive(Debug, Clone)]
pub struct AnchorOptions {
    pub weekend: Option<NaiveDate>,
    pub dry_run: bool,
    pub show_text: bool,
}

pub enum AnchorOutcome {
    DryRun {
        hash: String,
        memo: String,
    },
    Sent(Anchor),
    /// Already anchored; the memo onchain matches the forecast.
    Verified(Anchor),
}

async fn latest_live(client: &Client) -> Result<NaiveDate> {
    let r = client
        .query_one(
            "select max(w.friday_date) from weekends w
             where exists (select 1 from forecasts f where f.weekend_id = w.id and f.kind = 'live')",
            &[],
        )
        .await?;
    r.get::<_, Option<NaiveDate>>(0)
        .context("no weekend has a live forecast yet")
}

async fn load(client: &Client, weekend: Option<NaiveDate>) -> Result<LiveWeekend> {
    let friday = match weekend {
        Some(d) => d,
        None => latest_live(client).await?,
    };
    live::live_weekend(client, friday)
        .await?
        .with_context(|| format!("weekend {friday} has no live forecast to anchor"))
}

fn rpc_from_env() -> Result<Rpc> {
    let url = std::env::var("SOLANA_RPC_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .context("SOLANA_RPC_URL is not set")?;
    Rpc::new(&url)
}

/// Checks an anchor against the chain and the stored forecast.
pub async fn verify(rpc: &Rpc, w: &LiveWeekend, a: &Anchor) -> Result<()> {
    let text = canonical(w);
    let h = hash(&text);
    if h != a.hash {
        bail!(
            "the stored forecast hashes to {h}, but {} was anchored: the forecast changed",
            a.hash
        );
    }
    let cluster = rpc.cluster().await?;
    if cluster != a.cluster {
        bail!(
            "the anchor is on {}, but SOLANA_RPC_URL points at {cluster}",
            a.cluster
        );
    }
    let (memos, signers) = rpc.read_memos(&a.signature).await?;
    if !memos.iter().any(|m| m == &memo_text(w.friday_date, &h)) {
        bail!(
            "transaction {} carries no matching memo: {memos:?}",
            a.signature
        );
    }
    if !signers.contains(&a.payer) {
        bail!("transaction {} was not signed by {}", a.signature, a.payer);
    }
    Ok(())
}

pub async fn anchor(client: &Client, o: &AnchorOptions) -> Result<AnchorOutcome> {
    let w = load(client, o.weekend).await?;
    let text = canonical(&w);
    if o.show_text {
        eprint!("{text}");
    }
    let h = hash(&text);
    let memo = memo_text(w.friday_date, &h);

    if let Some(a) = live::anchor_for(client, w.id).await? {
        let rpc = rpc_from_env()?;
        verify(&rpc, &w, &a).await?;
        return Ok(AnchorOutcome::Verified(a));
    }
    if o.dry_run {
        return Ok(AnchorOutcome::DryRun { hash: h, memo });
    }

    let key = match std::env::var("SOLANA_KEYPAIR")
        .ok()
        .filter(|s| !s.is_empty())
    {
        Some(json) => solana::keypair_from_json(&json)?,
        None => {
            let path = std::env::var("SOLANA_KEYPAIR_PATH")
                .context("set SOLANA_KEYPAIR (JSON) or SOLANA_KEYPAIR_PATH")?;
            solana::keypair_from_json(&std::fs::read_to_string(&path)?)?
        }
    };
    let payer = solana::pubkey(&key);
    let rpc = rpc_from_env()?;
    let cluster = rpc.cluster().await?;
    let balance = rpc.balance(&payer).await?;
    if balance < MIN_BALANCE {
        bail!("{payer} on {cluster} has {balance} lamports; fund it with at least {MIN_BALANCE}");
    }
    let signature = rpc.send_memo(&key, &memo).await?;
    let a = Anchor {
        scheme: SCHEME.to_string(),
        hash: h,
        memo,
        cluster: cluster.to_string(),
        signature,
        payer,
        anchored_at: chrono::Utc::now(),
    };
    live::insert_anchor(client, w.id, &a).await?;
    Ok(AnchorOutcome::Sent(a))
}

pub fn print_anchor(friday: Option<NaiveDate>, o: &AnchorOutcome) {
    let show = |a: &Anchor| {
        println!("hash:      {}", a.hash);
        println!("memo:      {}", a.memo);
        println!("payer:     {} ({})", a.payer, a.cluster);
        println!("signature: {}", a.signature);
        println!(
            "explorer:  {}",
            solana::explorer_url(&a.signature, &a.cluster)
        );
    };
    let w = friday.map_or("latest".to_string(), |d| d.to_string());
    match o {
        AnchorOutcome::DryRun { hash, memo } => {
            println!("weekend {w}: dry run, nothing sent");
            println!("hash:      {hash}");
            println!("memo:      {memo}");
        }
        AnchorOutcome::Sent(a) => {
            println!("weekend {w}: forecast anchored on Solana");
            show(a);
        }
        AnchorOutcome::Verified(a) => {
            println!("weekend {w}: already anchored; onchain memo matches the stored forecast");
            show(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rust_decimal_macros::dec;
    use wws_db::live::LiveView;

    fn row(sym: &str, label: &str, f: &str, s: &str, g: &str) -> LiveView {
        LiveView {
            symbol: sym.into(),
            label: label.into(),
            t_f: f.into(),
            t_s: s.into(),
            implied_gap: g.into(),
            gap: dec!(0),
            failed: vec![],
            actual_gap: None,
            hit: None,
            abs_error: None,
            naive_abs_error: None,
        }
    }

    #[test]
    fn canonical_text_is_sorted_and_stable() {
        let w = LiveWeekend {
            id: 1,
            friday_date: NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
            cutoff_at: chrono::Utc.with_ymd_and_hms(2026, 12, 7, 1, 0, 0).unwrap(),
            monday_session: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            status: "forecast".into(),
            rows: vec![
                row("TSLAX", "noise", "400.1", "401.2", "0.0027"),
                row("AAPLX", "signal", "280.5", "281", "0.0017"),
            ],
        };
        let t = canonical(&w);
        assert_eq!(
            t,
            "wws-forecast-v1\nweekend=2026-12-04\ncutoff_at=2026-12-07T01:00:00Z\n\
             AAPLX,signal,280.5,281,0.0017\nTSLAX,noise,400.1,401.2,0.0027\n"
        );
        // `printf '%s' "$t" | sha256sum` gives the same value.
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let m = memo_text(w.friday_date, &hash(&t));
        assert!(m.len() < 200 && m.starts_with("Weekend Wall Street forecast 2026-12-04"));
    }
}
