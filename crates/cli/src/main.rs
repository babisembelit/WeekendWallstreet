//! `wws`: the only code that calls CoinGecko or Massive and the only code that writes to the database.

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "wws", version, about = "Weekend Wall Street jobs")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Apply pending database migrations (uses DATABASE_URL).
    Migrate,
    /// Compare the built-in market calendar with the sessions Massive reports.
    /// Keeps the response in memory; writes nothing.
    CheckCalendar {
        #[arg(long, default_value = "SPY")]
        ticker: String,
        #[arg(long, default_value = "2025-06-01")]
        from: NaiveDate,
        /// Defaults to yesterday (New York).
        #[arg(long)]
        to: Option<NaiveDate>,
    },
    /// Load the xStocks registry file into the stocks and pools tables.
    SeedRegistry {
        #[arg(long, default_value = "data/xstocks.json")]
        file: std::path::PathBuf,
    },
    /// Run every weekend from 1 July 2025 and write floors, threshold and skill to a report.
    Backtest,
    /// At the Sunday cutoff: compute implied gaps, apply trust gates, freeze the forecast.
    Forecast,
    /// After Monday's close: pull the Monday open and score the frozen forecast.
    Score,
    /// Rebuild one weekend from raw_responses and print forecasts and scores.
    Replay {
        /// Friday date of the weekend, e.g. 2026-11-28
        #[arg(long)]
        weekend: NaiveDate,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Cli::parse().command {
        Command::Migrate => {
            let url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
            let mut client = wws_db::connect(&url).await?;
            let applied = wws_db::migrate(&mut client).await?;
            if applied.is_empty() {
                println!("database is up to date");
            }
            for m in applied {
                println!("applied {:04}_{}", m.version, m.name);
            }
            Ok(())
        }
        Command::CheckCalendar { ticker, from, to } => check_calendar(&ticker, from, to).await,
        Command::SeedRegistry { file } => seed_registry(&file).await,
        Command::Backtest => bail!("backtest: not implemented yet (step 12)"),
        Command::Forecast => bail!("forecast: not implemented yet"),
        Command::Score => bail!("score: not implemented yet"),
        Command::Replay { weekend } => {
            bail!("replay --weekend {weekend}: not implemented yet (step 12)")
        }
    }
}

#[derive(serde::Deserialize)]
struct RegistryFile {
    stocks: Vec<RegistryStock>,
}

#[derive(serde::Deserialize)]
struct RegistryStock {
    coingecko_id: Option<String>,
    symbol: String,
    equity_ticker: String,
    name: String,
    issuer: String,
    solana_mint: Option<String>,
    #[serde(default)]
    in_scope: bool,
    #[serde(default)]
    pools: Vec<RegistryPool>,
}

#[derive(serde::Deserialize)]
struct RegistryPool {
    address: String,
    name: Option<String>,
    dex: Option<String>,
    quote_token: Option<String>,
    pool_created_at: Option<String>,
}

async fn seed_registry(file: &std::path::Path) -> Result<()> {
    use wws_db::registry::{PoolRow, StockRow};

    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let reg: RegistryFile =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", file.display()))?;
    let rows: Vec<_> = reg
        .stocks
        .iter()
        .map(|s| {
            (
                StockRow {
                    symbol: &s.symbol,
                    ticker: &s.equity_ticker,
                    name: &s.name,
                    issuer: &s.issuer,
                    coingecko_id: s.coingecko_id.as_deref(),
                    solana_mint: s.solana_mint.as_deref(),
                    in_scope: s.in_scope,
                },
                s.pools
                    .iter()
                    .map(|p| PoolRow {
                        address: &p.address,
                        name: p.name.as_deref(),
                        dex: p.dex.as_deref(),
                        quote_token: p.quote_token.as_deref(),
                        created_at: p.pool_created_at.as_deref(),
                    })
                    .collect(),
            )
        })
        .collect();

    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let mut client = wws_db::connect(&url).await?;
    let r = wws_db::registry::seed_registry(&mut client, &rows).await?;
    println!(
        "stocks: {}, pools: {}, pools shared with another stock (kept on the first): {}",
        r.stocks, r.pools, r.shared_pools_skipped
    );
    Ok(())
}

async fn check_calendar(ticker: &str, from: NaiveDate, to: Option<NaiveDate>) -> Result<()> {
    let to = to.unwrap_or_else(|| {
        chrono::Utc::now()
            .with_timezone(&chrono_tz::America::New_York)
            .date_naive()
            .pred_opt()
            .unwrap()
    });
    let key = std::env::var("MASSIVE_API_KEY").context("MASSIVE_API_KEY is not set")?;
    let massive = wws_ingest::massive::Massive::new(&key)?;
    let sink = wws_ingest::MemorySink::default();
    let bars = massive.daily_bars(&sink, ticker, from, to).await?;
    let dates: Vec<NaiveDate> = bars.iter().map(|b| b.session_date).collect();
    let check = wws_core::calendar::check_against_sessions(from, to, &dates)?;
    println!(
        "{ticker}: {} sessions reported between {from} and {to}",
        dates.len()
    );
    if check.is_clean() {
        println!("calendar matches");
        return Ok(());
    }
    for d in &check.unexpected_sessions {
        println!("  {ticker} traded on {d}, which the calendar lists as closed");
    }
    for d in &check.missing_sessions {
        println!("  calendar lists {d} as a session, but {ticker} has no bar");
    }
    bail!("calendar mismatch")
}
