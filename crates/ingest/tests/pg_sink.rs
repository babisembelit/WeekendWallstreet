//! PgSink against real Postgres, in a scratch schema that is dropped afterwards.
//!
//!     cargo test -p wws-ingest --test pg_sink -- --ignored

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use wws_ingest::{PgSink, RawRecord, RawSink, Source};

#[tokio::test]
#[ignore = "needs DATABASE_URL; run with --ignored"]
async fn pg_sink_stores_and_rows_are_append_only() {
    let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return;
    };
    let mut client = wws_db::connect(&url).await.unwrap();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let schema = format!("wws_test_{nanos}");
    client
        .batch_execute(&format!(
            "create schema {schema}; set search_path to {schema}"
        ))
        .await
        .unwrap();

    let result = async move {
        wws_db::migrate(&mut client).await.unwrap();
        let rec = RawRecord {
            source: Source::CoinGecko,
            url: "https://pro-api.coingecko.com/api/v3/onchain/networks/solana/pools/Pool111/ohlcv/hour?token=Mint111&limit=1".into(),
            params: json!({"token": "Mint111", "limit": "1"}),
            status: 200,
            body: r#"{"status":"OK","results":[]}"#.into(),
        };
        let id = PgSink(&client).save(&rec).await.unwrap();
        let row = client
            .query_one(
                "select source, status, params->>'limit', body, body_sha256 from raw_responses where id = $1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "coingecko");
        assert_eq!(row.get::<_, i32>(1), 200);
        assert_eq!(row.get::<_, String>(2), "1");
        assert_eq!(row.get::<_, String>(3), rec.body);
        assert_eq!(row.get::<_, String>(4), rec.sha256());
        assert!(client
            .execute(
                "update raw_responses set status = 500 where id = $1",
                &[&id]
            )
            .await
            .is_err());
    };
    let outcome = tokio::spawn(result).await;
    let cleanup = wws_db::connect(&url).await.unwrap();
    cleanup
        .batch_execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
    }
}
