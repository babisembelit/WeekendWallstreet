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
            source: Source::Massive,
            url: "https://api.massive.com/v2/aggs/ticker/NVDA/range/1/day/2026-11-27/2026-11-30?adjusted=false".into(),
            params: json!({"adjusted": "false"}),
            status: 200,
            body: r#"{"status":"OK","results":[]}"#.into(),
        };
        let id = PgSink(&client).save(&rec).await.unwrap();
        let row = client
            .query_one(
                "select source, status, params->>'adjusted', body, body_sha256 from raw_responses where id = $1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "massive");
        assert_eq!(row.get::<_, i32>(1), 200);
        assert_eq!(row.get::<_, String>(2), "false");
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
