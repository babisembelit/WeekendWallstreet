//! Offline tests: the CoinGecko client against a local wiremock server.

use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use rust_decimal_macros::dec;
use serde_json::json;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::{Error, MemorySink, Recorded, RetryPolicy, Source};

const POOL: &str = "Pool111";
const MINT: &str = "Xsc9qvGR1efVDFGLrVsmkzv3qi45LTBjeUKSPmx9qEh";

fn fast_retry() -> RetryPolicy {
    RetryPolicy {
        max_tries: 3,
        base_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(20),
    }
}

fn cg(server: &MockServer) -> CoinGecko {
    CoinGecko::with_options(&server.uri(), "test-key", Duration::ZERO, fast_retry()).unwrap()
}

fn ohlcv(rows: serde_json::Value) -> serde_json::Value {
    json!({"data": {"id": "x", "type": "ohlcv_request_response",
                    "attributes": {"ohlcv_list": rows}}, "meta": {}})
}

#[tokio::test]
async fn ohlcv_parses_sorts_and_stores_raw_without_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/onchain/networks/solana/pools/{POOL}/ohlcv/hour"
        )))
        .and(header("x-cg-pro-api-key", "test-key"))
        .and(query_param("token", MINT))
        .and(query_param("aggregate", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ohlcv(json!([
            [1764432000, 152.1, 153.0, 151.9, 152.55, 1200.5],
            [1764428400, 151.0, 152.2, 150.8, 152.1, 980.25]
        ]))))
        .expect(1)
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let candles = cg(&server)
        .pool_ohlcv_hour(&sink, POOL, MINT, None, 1000)
        .await
        .unwrap();

    assert_eq!(candles.len(), 2);
    assert!(candles[0].at < candles[1].at, "oldest first");
    assert_eq!(candles[1].close, dec!(152.55));
    assert_eq!(candles[0].volume_usd, dec!(980.25));
    let raw = sink.records();
    assert_eq!(raw.len(), 1);
    assert_eq!(raw[0].source, Source::CoinGecko);
    assert_eq!(raw[0].status, 200);
    assert!(
        !raw[0].url.contains("test-key"),
        "key must not be in the URL"
    );
    assert_eq!(raw[0].params["token"], MINT);
    assert_eq!(candles[0].raw_id, 1);
}

#[tokio::test]
async fn retries_429_then_stores_only_the_final_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ohlcv(json!([]))))
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let candles = cg(&server)
        .pool_ohlcv_hour(&sink, POOL, MINT, None, 10)
        .await
        .unwrap();
    assert!(candles.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
    assert_eq!(sink.records().len(), 1, "429s are retried, not stored");
}

#[tokio::test]
async fn gives_up_after_max_tries_and_stores_the_last_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503).set_body_string("busy"))
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let err = cg(&server).pool_snapshot(&sink, POOL).await.unwrap_err();
    assert!(
        matches!(
            err,
            Error::Status {
                status: 503,
                raw_id: 1,
                ..
            }
        ),
        "{err}"
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
    assert_eq!(sink.records()[0].body, "busy");
}

#[tokio::test]
async fn client_error_is_not_retried_but_is_stored() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_string("{\"error\":\"not found\"}"))
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let err = cg(&server).token_pools(&sink, MINT, 1).await.unwrap_err();
    assert!(matches!(err, Error::Status { status: 404, .. }));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(sink.records().len(), 1);
}

#[tokio::test]
async fn malformed_body_is_stored_before_the_parse_fails() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>oops</html>"))
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let err = cg(&server)
        .pool_ohlcv_hour(&sink, POOL, MINT, None, 10)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Parse { raw_id: 1, .. }), "{err}");
    assert_eq!(sink.records()[0].body, "<html>oops</html>");
}

#[tokio::test]
async fn range_pages_backwards_dedupes_and_trims() {
    let server = MockServer::start().await;
    let h = |n: i64| 1_764_000_000 + n * 3600;
    // First page (before = to): hours 3..=5. Second page (before = hour 3): hours 0..=3.
    Mock::given(method("GET"))
        .and(query_param("before_timestamp", h(6).to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_json(ohlcv(json!([
            [h(5), 1, 1, 1, 1, 1],
            [h(4), 1, 1, 1, 1, 1],
            [h(3), 1, 1, 1, 1, 1]
        ]))))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param("before_timestamp", h(3).to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_json(ohlcv(json!([
            [h(3), 1, 1, 1, 1, 1],
            [h(2), 1, 1, 1, 1, 1],
            [h(1), 1, 1, 1, 1, 1],
            [h(0), 1, 1, 1, 1, 1]
        ]))))
        .mount(&server)
        .await;

    let sink = MemorySink::default();
    let from = Utc.timestamp_opt(h(1), 0).unwrap();
    let to = Utc.timestamp_opt(h(6), 0).unwrap();
    let candles = cg(&server)
        .pool_ohlcv_hour_range(&sink, POOL, MINT, from, to)
        .await
        .unwrap();
    let hours: Vec<i64> = candles
        .iter()
        .map(|c| (c.at.timestamp() - h(0)) / 3600)
        .collect();
    assert_eq!(hours, vec![1, 2, 3, 4, 5]);
    assert_eq!(sink.records().len(), 2);
}

#[tokio::test]
async fn pacer_spaces_every_call() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ohlcv(json!([]))))
        .mount(&server)
        .await;
    let c = CoinGecko::with_options(&server.uri(), "k", Duration::from_millis(60), fast_retry())
        .unwrap();
    let sink = MemorySink::default();
    let start = Instant::now();
    for _ in 0..4 {
        c.pool_ohlcv_hour(&sink, POOL, MINT, None, 1).await.unwrap();
    }
    // First call goes at once; the next three wait 60 ms each.
    assert!(
        start.elapsed() >= Duration::from_millis(180),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn empty_key_is_rejected() {
    assert!(matches!(CoinGecko::new(" "), Err(Error::Config(_))));
}

#[tokio::test]
async fn offline_serves_recorded_responses_and_refuses_anything_else() {
    let pool = "P1";
    let body = json!({"data": {"attributes": {"ohlcv_list": [
        [1_763_600_400, 10, 11, 9, 10.5, 1000],
    ]}}});
    // Recorded params in a different order from the request: still a match.
    let cg = CoinGecko::offline(vec![Recorded {
        path: format!("/onchain/networks/solana/pools/{pool}/ohlcv/hour"),
        params: vec![
            ("token".into(), "MINT".into()),
            ("currency".into(), "usd".into()),
            ("limit".into(), "1000".into()),
            ("aggregate".into(), "1".into()),
        ],
        status: 200,
        body: body.to_string(),
    }]);
    let sink = MemorySink::default();

    let got = cg
        .pool_ohlcv_hour(&sink, pool, "MINT", None, 1000)
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].close, dec!(10.5));
    // Stored like a live response, under the real host, with no key.
    let rec = sink.records();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].source, Source::CoinGecko);
    assert!(rec[0].url.starts_with(wws_ingest::coingecko::BASE_URL));

    // A different token was never recorded: an error, nothing stored.
    let err = cg
        .pool_ohlcv_hour(&sink, pool, "OTHER", None, 1000)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Config(ref m) if m.contains("no recorded")),
        "{err}"
    );
    assert_eq!(sink.records().len(), 1);
}
