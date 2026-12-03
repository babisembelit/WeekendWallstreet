//! API clients for CoinGecko (onchain pool OHLCV) and Massive (equity daily bars).
//!
//! Rules (see TDD): store the raw response before parsing, back off and retry
//! on 429, stay under each plan's rate limit. HTTP client lands in step 10.

pub mod coingecko {}
pub mod massive {}
