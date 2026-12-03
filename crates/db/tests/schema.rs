//! Integration test against a real Postgres (Neon). Runs only when
//! DATABASE_URL is set; everything happens in a scratch schema that is dropped.
//!
//!     cargo test -p wws-db --test schema -- --ignored --nocapture

use std::time::{SystemTime, UNIX_EPOCH};

use wws_db::{connect, migrate, Client};

async fn scratch() -> Option<(Client, String)> {
    let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
    let url = std::env::var("DATABASE_URL").ok()?;
    let client = connect(&url).await.expect("connect");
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
    Some((client, schema))
}

async fn drop_scratch(client: &Client, schema: &str) {
    client
        .batch_execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}

fn err_text(e: tokio_postgres::Error) -> String {
    e.as_db_error()
        .map(|d| d.message().to_string())
        .unwrap_or_else(|| e.to_string())
}

async fn run(client: &mut Client) {
    // Migrations apply once and are a no-op the second time.
    assert_eq!(
        migrate(client).await.unwrap().len(),
        wws_db::MIGRATIONS.len()
    );
    assert!(migrate(client).await.unwrap().is_empty());

    // Fixtures: one stock, one weekend (Fri 28 Nov 2026 was an early close).
    client
        .batch_execute(
            "insert into stocks (symbol, ticker, name, issuer, in_scope)
                 values ('NVDAX', 'NVDA', 'NVIDIA xStock', 'Backed Finance (xStocks)', true);
             insert into weekends (friday_date, friday_close_at, cutoff_at, monday_session, monday_open_at)
                 values ('2026-11-27', '2026-11-27 18:00Z', '2026-11-30 01:00Z', '2026-11-30', '2026-11-30 14:30Z');",
        )
        .await
        .unwrap();

    // A live forecast published after the Monday open is rejected.
    let late = client
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, label, published_at)
                 values (1, 1, 'live', 'signal', '2026-11-30 14:30Z')",
            &[],
        )
        .await
        .unwrap_err();
    assert!(err_text(late).contains("not before the Monday open"));

    // A live forecast must carry published_at.
    assert!(client
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, label) values (1, 1, 'live', 'signal')",
            &[],
        )
        .await
        .is_err());

    // Published before the open: accepted, then frozen (N-1).
    client
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, label, implied_gap, published_at)
                 values (1, 1, 'live', 'signal', 0.012, '2026-11-30 01:00Z')",
            &[],
        )
        .await
        .unwrap();
    let upd = client
        .execute(
            "update forecasts set implied_gap = 0.05 where kind = 'live'",
            &[],
        )
        .await
        .unwrap_err();
    assert!(err_text(upd).contains("immutable"));
    let del = client
        .execute("delete from forecasts where kind = 'live'", &[])
        .await
        .unwrap_err();
    assert!(err_text(del).contains("immutable"));
    assert!(client
        .batch_execute("truncate forecasts cascade")
        .await
        .is_err());

    // Backtest forecasts stay recomputable.
    client
        .execute(
            "insert into forecasts (weekend_id, stock_id, kind, label, implied_gap)
                 values (1, 1, 'backtest', 'noise', 0.01)",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .execute(
                "update forecasts set implied_gap = 0.02 where kind = 'backtest'",
                &[]
            )
            .await
            .unwrap(),
        1
    );

    // raw_responses is append-only.
    client
        .execute(
            "insert into raw_responses (source, url, status, body, body_sha256)
                 values ('coingecko', 'https://pro-api.coingecko.com/x', 200, '{}', 'x')",
            &[],
        )
        .await
        .unwrap();
    assert!(client
        .execute("update raw_responses set status = 500", &[])
        .await
        .is_err());
    assert!(client
        .execute("delete from raw_responses", &[])
        .await
        .is_err());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL; run with --ignored"]
async fn schema_and_n1_rules() {
    let Some((mut client, schema)) = scratch().await else {
        eprintln!("DATABASE_URL not set, skipping");
        return;
    };
    let outcome = tokio::spawn(async move {
        run(&mut client).await;
        client
    })
    .await;
    // Always drop the scratch schema, even when an assertion failed.
    let cleanup = scratch_cleanup_client().await;
    drop_scratch(&cleanup, &schema).await;
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
    }
}

async fn scratch_cleanup_client() -> Client {
    connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap()
}
