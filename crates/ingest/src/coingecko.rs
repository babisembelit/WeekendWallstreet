//! CoinGecko Pro onchain endpoints (Analyst plan: 500 calls/min).

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::http::{Fetcher, Recorded, RetryPolicy};
use crate::num::decimal;
use crate::raw::{RawSink, Source};
use crate::{Error, Result};

pub const BASE_URL: &str = "https://pro-api.coingecko.com/api/v3";
/// 500 calls/min allows one per 120 ms; keep a margin.
pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(140);
/// Most candles one OHLCV call returns.
pub const MAX_CANDLES: u32 = 1000;

/// One hourly candle, priced in USD for the token that was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Candle {
    /// Candle start.
    pub at: DateTime<Utc>,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume_usd: Decimal,
    pub raw_id: i64,
}

/// Point-in-time pool state (reserves can't be fetched for the past).
#[derive(Debug, Clone, PartialEq)]
pub struct PoolSnapshot {
    pub address: String,
    pub reserve_usd: Option<Decimal>,
    pub base_token_price_usd: Option<Decimal>,
    pub quote_token_price_usd: Option<Decimal>,
    pub volume_usd_24h: Option<Decimal>,
    pub raw_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolInfo {
    pub address: String,
    pub name: String,
    pub dex: Option<String>,
    /// CoinGecko token ids, e.g. "solana_Xsc9…".
    pub base_token: Option<String>,
    pub quote_token: Option<String>,
    pub reserve_usd: Option<Decimal>,
    pub created_at: Option<DateTime<Utc>>,
}

pub struct CoinGecko {
    f: Fetcher,
}

impl CoinGecko {
    pub fn new(api_key: &str) -> Result<Self> {
        Self::with_options(BASE_URL, api_key, DEFAULT_INTERVAL, RetryPolicy::default())
    }

    /// For tests and other plans: a different base URL, pace or retry policy.
    pub fn with_options(
        base_url: &str,
        api_key: &str,
        interval: Duration,
        retry: RetryPolicy,
    ) -> Result<Self> {
        if api_key.trim().is_empty() {
            return Err(Error::Config("COINGECKO_API_KEY is empty".into()));
        }
        Ok(Self {
            f: Fetcher::new(
                Source::CoinGecko,
                base_url,
                ("x-cg-pro-api-key", api_key.trim().to_string()),
                interval,
                retry,
            )?,
        })
    }

    /// A client that answers only from `recorded` responses (paths relative
    /// to [`BASE_URL`]): no network and no API key. For offline replays.
    pub fn offline(recorded: Vec<Recorded>) -> Self {
        Self {
            f: Fetcher::recorded(Source::CoinGecko, BASE_URL, recorded),
        }
    }

    /// One page of hourly candles ending before `before` (newest first from the
    /// API; returned oldest first). `token` is the mint whose price is wanted,
    /// because the xStock can be either side of a pool.
    pub async fn pool_ohlcv_hour<S: RawSink>(
        &self,
        sink: &S,
        pool: &str,
        token: &str,
        before: Option<DateTime<Utc>>,
        limit: u32,
    ) -> Result<Vec<Candle>> {
        let mut params = vec![
            ("aggregate", "1".to_string()),
            ("limit", limit.min(MAX_CANDLES).to_string()),
            ("currency", "usd".to_string()),
            ("token", token.to_string()),
        ];
        if let Some(b) = before {
            params.push(("before_timestamp", b.timestamp().to_string()));
        }
        let got = self
            .f
            .get(
                sink,
                &format!("/onchain/networks/solana/pools/{pool}/ohlcv/hour"),
                &params,
            )
            .await?;
        let v = self.json(&got.body, got.raw_id)?;
        let list = v
            .pointer("/data/attributes/ohlcv_list")
            .and_then(Value::as_array)
            .ok_or_else(|| self.parse_err(got.raw_id, "missing data.attributes.ohlcv_list"))?;
        let mut out = Vec::with_capacity(list.len());
        for row in list {
            out.push(
                candle(row, got.raw_id)
                    .ok_or_else(|| self.parse_err(got.raw_id, &format!("bad candle {row}")))?,
            );
        }
        out.sort_by_key(|c| c.at);
        Ok(out)
    }

    /// All hourly candles with `from <= at < to`, paging backwards from `to`.
    /// Hours with no swaps are absent (the API skips empty intervals).
    pub async fn pool_ohlcv_hour_range<S: RawSink>(
        &self,
        sink: &S,
        pool: &str,
        token: &str,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Candle>> {
        let mut by_at = BTreeMap::new();
        let mut before = to;
        loop {
            let page = self
                .pool_ohlcv_hour(sink, pool, token, Some(before), MAX_CANDLES)
                .await?;
            let Some(oldest) = page.first().map(|c| c.at) else {
                break;
            };
            for c in page {
                by_at.entry(c.at).or_insert(c);
            }
            if oldest <= from || oldest >= before {
                break;
            }
            before = oldest;
        }
        Ok(by_at
            .into_values()
            .filter(|c| c.at >= from && c.at < to)
            .collect())
    }

    pub async fn pool_snapshot<S: RawSink>(&self, sink: &S, pool: &str) -> Result<PoolSnapshot> {
        let got = self
            .f
            .get(sink, &format!("/onchain/networks/solana/pools/{pool}"), &[])
            .await?;
        let v = self.json(&got.body, got.raw_id)?;
        let a = v
            .pointer("/data/attributes")
            .ok_or_else(|| self.parse_err(got.raw_id, "missing data.attributes"))?;
        Ok(PoolSnapshot {
            address: a["address"].as_str().unwrap_or(pool).to_string(),
            reserve_usd: decimal(&a["reserve_in_usd"]),
            base_token_price_usd: decimal(&a["base_token_price_usd"]),
            quote_token_price_usd: decimal(&a["quote_token_price_usd"]),
            volume_usd_24h: decimal(&a["volume_usd"]["h24"]),
            raw_id: got.raw_id,
        })
    }

    /// One page (up to 20) of a token's Solana pools.
    pub async fn token_pools<S: RawSink>(
        &self,
        sink: &S,
        mint: &str,
        page: u32,
    ) -> Result<Vec<PoolInfo>> {
        let got = self
            .f
            .get(
                sink,
                &format!("/onchain/networks/solana/tokens/{mint}/pools"),
                &[("page", page.to_string())],
            )
            .await?;
        let v = self.json(&got.body, got.raw_id)?;
        let data = v
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| self.parse_err(got.raw_id, "missing data"))?;
        Ok(data
            .iter()
            .filter_map(|p| {
                let a = p.get("attributes")?;
                let rel = |k: &str| {
                    p.pointer(&format!("/relationships/{k}/data/id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                Some(PoolInfo {
                    address: a["address"].as_str()?.to_string(),
                    name: a["name"].as_str().unwrap_or_default().to_string(),
                    dex: rel("dex"),
                    base_token: rel("base_token"),
                    quote_token: rel("quote_token"),
                    reserve_usd: decimal(&a["reserve_in_usd"]),
                    created_at: a["pool_created_at"]
                        .as_str()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                        .map(|d| d.with_timezone(&Utc)),
                })
            })
            .collect())
    }

    fn json(&self, body: &str, raw_id: i64) -> Result<Value> {
        serde_json::from_str(body).map_err(|e| self.parse_err(raw_id, &e.to_string()))
    }

    fn parse_err(&self, raw_id: i64, message: &str) -> Error {
        Error::Parse {
            api: self.f.source(),
            raw_id,
            message: message.to_string(),
        }
    }
}

fn candle(row: &Value, raw_id: i64) -> Option<Candle> {
    let r = row.as_array()?;
    if r.len() < 6 {
        return None;
    }
    let ts = r[0].as_i64().or_else(|| r[0].as_f64().map(|f| f as i64))?;
    Some(Candle {
        at: DateTime::from_timestamp(ts, 0)?,
        open: decimal(&r[1])?,
        high: decimal(&r[2])?,
        low: decimal(&r[3])?,
        close: decimal(&r[4])?,
        volume_usd: decimal(&r[5])?,
        raw_id,
    })
}
