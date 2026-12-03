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
        Command::Backtest => bail!("backtest: not implemented yet (step 12)"),
        Command::Forecast => bail!("forecast: not implemented yet"),
        Command::Score => bail!("score: not implemented yet"),
        Command::Replay { weekend } => {
            bail!("replay --weekend {weekend}: not implemented yet (step 12)")
        }
    }
}
