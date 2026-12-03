//! Live check of both clients against the real APIs. Responses are kept in
//! memory only: raw_responses in Neon is append-only, so test rows would stay.
//!
//!     cargo run -p wws-ingest --example smoke
//!
//! Uses the 27-30 Nov 2026 weekend (Friday was an early close, 1 pm ET).

use chrono::{NaiveDate, TimeZone, Utc};
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::massive::Massive;
use wws_ingest::MemorySink;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
    let sink = MemorySink::default();

    let reg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/xstocks.json"
    ))?)?;
    let nvdax = reg["stocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["symbol"] == "NVDAX")
        .unwrap();
    let mint = nvdax["solana_mint"].as_str().unwrap();
    let pool = nvdax["pools"][0]["address"].as_str().unwrap();
    println!("NVDAX pool {} ({})", pool, nvdax["pools"][0]["name"]);

    let cg = CoinGecko::new(&std::env::var("COINGECKO_API_KEY")?)?;
    let from = Utc.with_ymd_and_hms(2026, 11, 27, 18, 0, 0).unwrap(); // Fri 1 pm ET
    let to = Utc.with_ymd_and_hms(2026, 11, 30, 15, 0, 0).unwrap(); // Mon 10 am ET
    let candles = cg
        .pool_ohlcv_hour_range(&sink, pool, mint, from, to)
        .await?;
    println!("hourly candles over the weekend: {}", candles.len());
    for c in candles
        .iter()
        .take(2)
        .chain(candles.iter().rev().take(2).rev())
    {
        println!(
            "  {}  close {}  volume ${}",
            c.at,
            c.close,
            c.volume_usd.round_dp(0)
        );
    }
    let snap = cg.pool_snapshot(&sink, pool).await?;
    println!(
        "pool now: reserve ${}, base price {:?}",
        snap.reserve_usd.unwrap_or_default().round_dp(0),
        snap.base_token_price_usd.map(|p| p.round_dp(2))
    );

    let m = Massive::new(&std::env::var("MASSIVE_API_KEY")?)?;
    let bars = m
        .daily_bars(
            &sink,
            "NVDA",
            NaiveDate::from_ymd_opt(2026, 11, 24).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        )
        .await?;
    for b in &bars {
        println!(
            "  NVDA {}  open {}  close {}",
            b.session_date, b.open, b.close
        );
    }

    let raw = sink.records();
    println!(
        "raw responses kept: {} (statuses {:?})",
        raw.len(),
        raw.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    let (cg_key, m_key) = (
        std::env::var("COINGECKO_API_KEY")?,
        std::env::var("MASSIVE_API_KEY")?,
    );
    assert!(raw
        .iter()
        .all(|r| !r.url.contains(&cg_key) && !r.url.contains(&m_key)));
    println!("no API key in any stored URL");
    Ok(())
}
