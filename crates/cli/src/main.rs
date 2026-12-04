//! `wws`: the only code that calls CoinGecko and the only code that writes to the database.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "wws", version, about = "Weekend Wall Street jobs")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// Parsed once at startup; a large variant costs nothing here.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Apply pending database migrations (uses DATABASE_URL).
    Migrate,
    /// Load the xStocks registry file into the stocks and pools tables.
    SeedRegistry {
        #[arg(long, default_value = "data/xstocks.json")]
        file: std::path::PathBuf,
    },
    /// Fetch data for, and run, the backtest over every completed weekend since launch.
    Backtest {
        #[command(subcommand)]
        action: BacktestAction,
    },
    /// At the Sunday cutoff: fetch the weekend's candles and pool depth, apply
    /// the trust gates and freeze the live forecast (N-1). Waits for the cutoff
    /// candle if started up to 2 h early. Safe to re-run.
    Forecast {
        /// Last session before the weekend; default: the current weekend.
        #[arg(long)]
        weekend: Option<NaiveDate>,
        /// Parameters file (from `backtest run --save-params`); default: the flags.
        #[arg(long)]
        params_file: Option<std::path::PathBuf>,
        /// Compute and print; write nothing (any weekend, any time).
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
    },
    /// After T_M (11:00 am ET Monday by default): read the token's post-open
    /// price and score every frozen live forecast that has none. Safe to re-run.
    Score {
        /// Compute and print; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Hash the frozen live forecast and write the hash to Solana in an SPL
    /// Memo transaction (P-13). If already anchored, checks the memo onchain
    /// against the stored forecast. Needs SOLANA_RPC_URL, and SOLANA_KEYPAIR
    /// (Solana CLI JSON) or SOLANA_KEYPAIR_PATH to send.
    Anchor {
        /// Last session before the weekend; default: the latest live weekend.
        #[arg(long)]
        weekend: Option<NaiveDate>,
        /// Compute and print the hash and memo; send nothing.
        #[arg(long)]
        dry_run: bool,
        /// Also print the canonical text that is hashed (to stderr).
        #[arg(long)]
        show_text: bool,
    },
    /// Print a draft X thread for a live weekend (Sunday forecast, and the
    /// Monday check once scored). Nothing is posted.
    Thread {
        /// Last session before the weekend, e.g. 2026-12-04.
        #[arg(long)]
        weekend: NaiveDate,
        /// Site the thread links to.
        #[arg(long, env = "WWS_SITE_URL", default_value = wws_jobs::thread::DEFAULT_SITE)]
        site: String,
    },
    /// Rebuild one weekend and print forecasts and scores: from stored data
    /// (`--weekend`, needs DATABASE_URL), or from a recorded fixture
    /// (`--fixture`, needs no API key and no database).
    Replay {
        /// Last session before the weekend (usually the Friday), e.g. 2026-11-27.
        #[arg(long, required_unless_present = "fixture", conflicts_with = "fixture")]
        weekend: Option<NaiveDate>,
        /// Recorded CoinGecko responses for one weekend, e.g. data/replay/2026-11-20.json.
        #[arg(long)]
        fixture: Option<std::path::PathBuf>,
        /// Parameters file (from `backtest run --save-params`); default: the flags.
        #[arg(long)]
        params_file: Option<std::path::PathBuf>,
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum BacktestAction {
    /// Bring pool candles (CoinGecko) up to date. Incremental: only what isn't
    /// stored yet is fetched, and every response is kept.
    Fetch {
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
    },
    /// Forecast and score every completed weekend of one period from stored
    /// data. No API calls.
    Run {
        /// `tuning` (to 26 Jun 2026: choose parameters here) or `holdout`
        /// (1 Jul – 27 Nov 2026: headline numbers, committed parameters, run once).
        #[arg(long, default_value = "tuning", value_parser = parse_period)]
        period: wws_core::split::Period,
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
        /// Holdout: the committed parameters file it must use.
        #[arg(long, default_value = "params/backtest.json")]
        params_file: std::path::PathBuf,
        /// Tuning: write the parameter flags used to this file, to commit.
        #[arg(long)]
        save_params: Option<std::path::PathBuf>,
        /// Holdout: run it again, giving the reason (kept in the report).
        #[arg(long)]
        rerun_reason: Option<String>,
        /// Replace the stored backtest rows of these weekends with this run.
        #[arg(long)]
        write: bool,
        /// Where to write the JSON report (default: reports/backtest/run-<time>.json).
        #[arg(long)]
        json: Option<std::path::PathBuf>,
    },
    /// Run many parameter variants over the tuning period (never the holdout)
    /// from stored candles, and print one comparison table.
    Sweep {
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
        #[command(flatten)]
        sweep: wws_jobs::sweep::SweepArgs,
        /// Rows to print (all go to the JSON report).
        #[arg(long, default_value_t = 25)]
        top: usize,
        /// Where to write the JSON report (default: reports/backtest/sweep-tuning-<time>.json).
        #[arg(long)]
        json: Option<std::path::PathBuf>,
    },
    /// Record one weekend's CoinGecko responses (live, nothing written to Neon) as a
    /// fixture for the offline golden replay test.
    RecordFixture {
        /// Last session before the weekend, e.g. 2026-11-27.
        #[arg(long)]
        weekend: NaiveDate,
        #[arg(long, default_value = "crates/cli/tests/fixtures/replay.json")]
        out: std::path::PathBuf,
        #[command(flatten)]
        params: wws_jobs::backtest::ParamArgs,
    },
}

fn parse_period(s: &str) -> Result<wws_core::split::Period, String> {
    match s {
        "tuning" => Ok(wws_core::split::Period::Tuning),
        "holdout" => Ok(wws_core::split::Period::Holdout),
        _ => Err("use tuning or holdout".into()),
    }
}

async fn db() -> Result<wws_db::Client> {
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    Ok(wws_db::connect(&url).await?)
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
        Command::SeedRegistry { file } => seed_registry(&file).await,
        Command::Backtest {
            action: BacktestAction::Fetch { params },
        } => {
            let client = db().await?;
            let s = wws_jobs::backtest::fetch(&client, &params).await?;
            println!(
                "pools fetched: {}, candles added: {}",
                s.pools, s.candles_added
            );
            for f in &s.failures {
                println!("  failed: {f}");
            }
            Ok(())
        }
        Command::Backtest {
            action:
                BacktestAction::Run {
                    period,
                    params,
                    params_file,
                    save_params,
                    rerun_reason,
                    write,
                    json,
                },
        } => {
            let mut client = db().await?;
            let opts = wws_jobs::backtest::RunOptions {
                period,
                params_file,
                save_params,
                rerun_reason,
                write,
                json_out: json,
            };
            let r = wws_jobs::backtest::run(&mut client, &params, &opts).await?;
            wws_jobs::backtest::print_report(&r);
            Ok(())
        }
        Command::Backtest {
            action:
                BacktestAction::RecordFixture {
                    weekend,
                    out,
                    params,
                },
        } => {
            let client = db().await?;
            let n = wws_jobs::backtest::record_fixture(&client, &params, weekend, &out).await?;
            println!("recorded {n} responses to {}", out.display());
            Ok(())
        }
        Command::Backtest {
            action:
                BacktestAction::Sweep {
                    params,
                    sweep,
                    top,
                    json,
                },
        } => {
            let client = db().await?;
            let rows = wws_jobs::sweep::sweep(&client, &params, &sweep, json).await?;
            wws_jobs::sweep::print_sweep(&rows, top);
            Ok(())
        }
        Command::Forecast {
            weekend,
            params_file,
            dry_run,
            params,
        } => {
            let mut client = db().await?;
            let opts = wws_jobs::live::ForecastOptions {
                weekend,
                params_file,
                dry_run,
            };
            let s = wws_jobs::live::forecast(&mut client, &params, &opts).await?;
            wws_jobs::live::print_forecast(&s);
            Ok(())
        }
        Command::Score { dry_run } => {
            let mut client = db().await?;
            let s = wws_jobs::live::score(&mut client, &wws_jobs::live::ScoreOptions { dry_run })
                .await?;
            wws_jobs::live::print_score(&s, dry_run);
            Ok(())
        }
        Command::Anchor {
            weekend,
            dry_run,
            show_text,
        } => {
            let client = db().await?;
            let out = wws_jobs::anchor::anchor(
                &client,
                &wws_jobs::anchor::AnchorOptions {
                    weekend,
                    dry_run,
                    show_text,
                },
            )
            .await?;
            wws_jobs::anchor::print_anchor(weekend, &out);
            Ok(())
        }
        Command::Thread { weekend, site } => {
            let client = db().await?;
            let t = wws_jobs::thread::thread(&client, weekend, &site).await?;
            wws_jobs::thread::print_thread(&t);
            Ok(())
        }
        Command::Replay {
            weekend,
            fixture,
            params_file,
            params,
        } => {
            let params = wws_jobs::live::load_params(&params, &params_file)?;
            let out = match (fixture, weekend) {
                (Some(path), _) => {
                    let fx = wws_jobs::fixture::Fixture::load(&path)?;
                    println!(
                        "Replaying the weekend after {} from {} (recorded CoinGecko responses; no API key or database)\n",
                        fx.weekend,
                        path.display()
                    );
                    wws_jobs::fixture::replay_offline(&fx, &params).await?
                }
                (None, Some(weekend)) => {
                    let client = db().await?;
                    wws_jobs::backtest::replay(&client, &params, weekend).await?
                }
                (None, None) => unreachable!("clap requires --weekend or --fixture"),
            };
            wws_jobs::backtest::print_replay(&out);
            Ok(())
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
    base_token: Option<String>,
    reserve_usd: Option<serde_json::Number>,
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
                        base_token: p.base_token.as_deref(),
                        reserve_usd: p.reserve_usd.as_ref().map(|n| n.to_string()),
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
