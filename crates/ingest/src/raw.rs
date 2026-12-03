//! Where raw API responses are kept before parsing.

use std::fmt;
use std::future::Future;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// The `raw_responses.source` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    CoinGecko,
    Massive,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::CoinGecko => "coingecko",
            Source::Massive => "massive",
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One final HTTP response, as received.
#[derive(Debug, Clone)]
pub struct RawRecord {
    pub source: Source,
    /// Full request URL including the query string. Never contains a key.
    pub url: String,
    /// The query parameters, also kept as JSON for lookups.
    pub params: serde_json::Value,
    pub status: u16,
    pub body: String,
}

impl RawRecord {
    pub fn sha256(&self) -> String {
        Sha256::digest(self.body.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Stores raw responses and returns their id.
pub trait RawSink: Sync {
    fn save(&self, record: &RawRecord) -> impl Future<Output = Result<i64>> + Send;
}

/// Writes to the `raw_responses` table (append-only, see migration 0001).
pub struct PgSink<'a>(pub &'a tokio_postgres::Client);

impl RawSink for PgSink<'_> {
    async fn save(&self, r: &RawRecord) -> Result<i64> {
        let row = self
            .0
            .query_one(
                "insert into raw_responses (source, url, params, status, body, body_sha256)
                 values ($1, $2, $3::text::jsonb, $4, $5, $6)
                 returning id",
                &[
                    &r.source.as_str(),
                    &r.url,
                    &r.params.to_string(),
                    &i32::from(r.status),
                    &r.body,
                    &r.sha256(),
                ],
            )
            .await
            .map_err(|e| Error::Store(e.to_string()))?;
        Ok(row.get(0))
    }
}

/// Keeps responses in memory: tests, dry runs and smoke checks that must not
/// write to the append-only production table.
#[derive(Default)]
pub struct MemorySink {
    records: Mutex<Vec<RawRecord>>,
}

impl MemorySink {
    pub fn records(&self) -> Vec<RawRecord> {
        self.records.lock().unwrap().clone()
    }
}

impl RawSink for MemorySink {
    async fn save(&self, r: &RawRecord) -> Result<i64> {
        let mut v = self.records.lock().unwrap();
        v.push(r.clone());
        Ok(v.len() as i64)
    }
}
