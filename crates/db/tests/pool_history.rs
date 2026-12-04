//! `pool_history` against a real Postgres (Neon), in a scratch schema that is
//! dropped afterwards.
//!
//!     cargo test -p wws-db --test pool_history -- --ignored

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{TimeZone, Utc};
use wws_db::market::{history_complete_to_many, set_history_complete_to};
use wws_db::{connect, migrate};

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn complete_to_is_recorded_and_never_moves_back() {
    let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return;
    };
    let mut client = connect(&url).await.expect("connect");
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
    {
        migrate(&mut client).await.unwrap();
        client
            .batch_execute(
                "insert into stocks (symbol, ticker, name, issuer, in_scope)
                     values ('NVDAX', 'NVDA', 'NVIDIA xStock', 'Backed Finance (xStocks)', true);
                 insert into pools (stock_id, pool_address) values (1, 'Pool111'), (1, 'Pool222');",
            )
            .await
            .unwrap();
        let nov = |d| Utc.with_ymd_and_hms(2026, 11, d, 0, 0, 0).unwrap();

        assert!(history_complete_to_many(&client, &[1, 2])
            .await
            .unwrap()
            .is_empty());
        set_history_complete_to(&client, 1, nov(20)).await.unwrap();
        set_history_complete_to(&client, 1, nov(10)).await.unwrap(); // never moves back
        set_history_complete_to(&client, 2, nov(5)).await.unwrap();
        set_history_complete_to(&client, 2, nov(25)).await.unwrap();

        let got = history_complete_to_many(&client, &[1, 2]).await.unwrap();
        assert_eq!(got.get(&1), Some(&nov(20)));
        assert_eq!(got.get(&2), Some(&nov(25)));
    }
    client
        .batch_execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}
