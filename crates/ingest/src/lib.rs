//! API client for CoinGecko (onchain pools, OHLCV and depth). It is the only
//! external data source: no equity prices are fetched or stored (N-9).
//!
//! Rules (TDD and N-4):
//! - every final response, errors included, is stored in `raw_responses`
//!   *before* it is parsed, so each number traces back to the bytes it came from;
//! - the client paces its calls under the plan's rate limit, counting every
//!   attempt, retries included;
//! - 429, 5xx and network errors are retried with exponential backoff,
//!   honouring `Retry-After`.
//!
//! API keys travel in headers, never in the URL, so stored URLs hold no secrets.

pub mod coingecko;
mod http;
mod num;
pub mod raw;

pub use http::{Fetched, Recorded, RetryPolicy};
pub use raw::{MemorySink, PgSink, RawRecord, RawSink, Source};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{api} returned HTTP {status} (raw_responses id {raw_id})")]
    Status {
        api: Source,
        status: u16,
        raw_id: i64,
    },
    #[error("request to {api} failed after {tries} tries: {message}")]
    Transport {
        api: Source,
        tries: u32,
        message: String,
    },
    #[error("could not parse {api} response (raw_responses id {raw_id}): {message}")]
    Parse {
        api: Source,
        raw_id: i64,
        message: String,
    },
    #[error("could not store raw response: {0}")]
    Store(String),
    #[error("{0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Installs ring as the process-wide rustls provider (shared with wws-db).
/// Safe to call more than once.
pub(crate) fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
