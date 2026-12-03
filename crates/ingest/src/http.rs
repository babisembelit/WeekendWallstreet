//! Rate-limited GET with retries; stores the final response before returning it.

use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use tokio::time::Instant;

use crate::raw::{RawRecord, RawSink, Source};
use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Total attempts, the first one included.
    pub max_tries: u32,
    /// First backoff; doubles each retry.
    pub base_backoff: Duration,
    /// Upper bound for one backoff, `Retry-After` included.
    pub max_backoff: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_tries: 6,
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

/// A successful response, already stored.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub raw_id: i64,
    pub body: String,
}

/// Spaces calls at least `interval` apart. Every attempt takes a slot.
struct Pacer {
    interval: Duration,
    next: Mutex<Option<Instant>>,
}

impl Pacer {
    async fn wait(&self) {
        let at = {
            let mut next = self.next.lock().unwrap();
            let now = Instant::now();
            let at = next.map_or(now, |n| n.max(now));
            *next = Some(at + self.interval);
            at
        };
        tokio::time::sleep_until(at).await;
    }
}

pub(crate) struct Fetcher {
    http: reqwest::Client,
    base_url: String,
    source: Source,
    pacer: Pacer,
    retry: RetryPolicy,
}

impl Fetcher {
    pub(crate) fn new(
        source: Source,
        base_url: &str,
        auth_header: (&'static str, String),
        interval: Duration,
        retry: RetryPolicy,
    ) -> Result<Self> {
        crate::install_crypto_provider();
        let mut headers = HeaderMap::new();
        let mut value = HeaderValue::from_str(&auth_header.1)
            .map_err(|_| Error::Config(format!("{source} API key has invalid characters")))?;
        value.set_sensitive(true);
        headers.insert(HeaderName::from_static(auth_header.0), value);
        headers.insert(
            reqwest::header::ACCEPT,
            HeaderValue::from_static("application/json"),
        );
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent(concat!("weekend-wall-street/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| Error::Config(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            source,
            pacer: Pacer {
                interval,
                next: Mutex::new(None),
            },
            retry,
        })
    }

    pub(crate) async fn get<S: RawSink>(
        &self,
        sink: &S,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Fetched> {
        let mut url = reqwest::Url::parse(&format!("{}{}", self.base_url, path))
            .map_err(|e| Error::Config(format!("bad URL for {path}: {e}")))?;
        if !params.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
        }
        let params_json = serde_json::Value::Object(
            params
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.clone())))
                .collect(),
        );

        let mut last_err = String::new();
        for attempt in 1..=self.retry.max_tries {
            self.pacer.wait().await;
            let resp = match self.http.get(url.clone()).send().await {
                Ok(r) => r,
                Err(e) => {
                    last_err = without_url(e);
                    tracing::warn!(source = %self.source, attempt, "request failed: {last_err}");
                    if attempt < self.retry.max_tries {
                        tokio::time::sleep(self.backoff(attempt, None)).await;
                    }
                    continue;
                }
            };
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let retryable = status == 429 || (500..600).contains(&status);
            if retryable && attempt < self.retry.max_tries {
                tracing::warn!(source = %self.source, attempt, status, "retrying");
                tokio::time::sleep(self.backoff(attempt, retry_after)).await;
                continue;
            }

            let body = match resp.text().await {
                Ok(b) => b,
                Err(e) => {
                    last_err = without_url(e);
                    if attempt < self.retry.max_tries {
                        tokio::time::sleep(self.backoff(attempt, None)).await;
                    }
                    continue;
                }
            };
            // Stored before anything looks inside it.
            let raw_id = sink
                .save(&RawRecord {
                    source: self.source,
                    url: url.to_string(),
                    params: params_json.clone(),
                    status,
                    body: body.clone(),
                })
                .await?;
            if !(200..300).contains(&status) {
                return Err(Error::Status {
                    api: self.source,
                    status,
                    raw_id,
                });
            }
            return Ok(Fetched { raw_id, body });
        }
        Err(Error::Transport {
            api: self.source,
            tries: self.retry.max_tries,
            message: last_err,
        })
    }

    fn backoff(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let exp = self
            .retry
            .base_backoff
            .saturating_mul(1u32 << (attempt - 1).min(16));
        retry_after.unwrap_or(exp).min(self.retry.max_backoff)
    }

    pub(crate) fn source(&self) -> Source {
        self.source
    }
}

/// reqwest errors include the URL; ours hold no key, but keep messages short.
fn without_url(e: reqwest::Error) -> String {
    e.without_url().to_string()
}
