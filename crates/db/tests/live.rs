//! Live forecast and score storage against a real Postgres (Neon), in a
//! scratch schema that is dropped afterwards.
//!
//!     cargo test -p wws-db --test live -- --ignored --nocapture

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use serde_json::json;
use wws_db::live::{self, LiveResult, LiveRow, PointSnapshot, Published};
use wws_db::market::WeekendRow;
use wws_db::{connect, migrate};

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn publish_once_then_score() {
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

    // A failed assertion leaves the schema behind; `cargo run -p wws-db
    // --example inspect` lists leftovers (same as the schema test).
    {
        migrate(&mut client).await.unwrap();
        client
            .batch_execute(
                "insert into stocks (symbol, ticker, name, issuer, in_scope)
                     values ('NVDAX', 'NVDA', 'NVIDIA xStock', 'Backed Finance (xStocks)', true);
                 insert into pools (stock_id, pool_address) values (1, 'Pool111');
                 insert into raw_responses (source, url, params, status, body, body_sha256)
                     values ('coingecko', 'https://x/pool', '{}', 200, '{}', 'x');",
            )
            .await
            .unwrap();
        let utc = |y, m, d, h, mi| Utc.with_ymd_and_hms(y, m, d, h, mi, 0).unwrap();
        // Weekend of Sat 9 Jan 2027: still in the future, so publishing is allowed.
        let w = WeekendRow {
            friday_date: NaiveDate::from_ymd_opt(2027, 1, 8).unwrap(),
            friday_close_at: utc(2027, 1, 8, 21, 0),
            cutoff_at: utc(2027, 1, 11, 1, 0),
            monday_session: NaiveDate::from_ymd_opt(2027, 1, 11).unwrap(),
            monday_open_at: utc(2027, 1, 11, 14, 30),
            t_m_at: utc(2027, 1, 11, 16, 0),
        };
        let n = live::insert_point_snapshots(
            &client,
            &[PointSnapshot {
                pool_id: 1,
                at: utc(2027, 1, 11, 1, 5),
                reserve_usd: Some(Decimal::new(250_000, 0)),
                raw_id: 1,
            }],
        )
        .await
        .unwrap();
        assert_eq!(n, 1);

        let row = LiveRow {
            stock_id: 1,
            t_f: Decimal::new(100, 0),
            t_s: Decimal::new(102, 0),
            implied_gap: Decimal::new(2, 2),
            label: "signal",
            trust: json!({}),
            inputs: json!({"params": {}}),
            raw_ids: vec![1],
        };
        assert_eq!(
            live::publish_live(&mut client, &w, std::slice::from_ref(&row))
                .await
                .unwrap(),
            Published::Now { forecasts: 1 }
        );
        // A second run (scheduled and manual) changes nothing.
        assert_eq!(
            live::publish_live(&mut client, &w, &[row]).await.unwrap(),
            Published::Already { forecasts: 1 }
        );

        // Not pending before T_M; pending after.
        assert!(live::pending_live(&client, utc(2027, 1, 11, 15, 0))
            .await
            .unwrap()
            .is_empty());
        let pending = live::pending_live(&client, utc(2027, 1, 11, 16, 15))
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].t_f, Decimal::new(100, 0));

        let res = LiveResult {
            forecast_id: pending[0].forecast_id,
            t_m: Decimal::new(101, 0),
            t_m_window: "close of the 1h candle ending 11:00 ET".into(),
            actual_gap: Decimal::new(1, 2),
            hit: Some(true),
            abs_error: Decimal::new(1, 2),
            naive_abs_error: Decimal::new(1, 2),
            raw_ids: vec![1],
        };
        assert_eq!(
            live::insert_live_results(&mut client, w.friday_date, std::slice::from_ref(&res))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            live::insert_live_results(&mut client, w.friday_date, &[res])
                .await
                .unwrap(),
            0
        );
        let status: String = client
            .query_one(
                "select status from weekends where friday_date = '2027-01-08'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(status, "scored");
        assert!(live::pending_live(&client, utc(2027, 1, 12, 0, 0))
            .await
            .unwrap()
            .is_empty());

        // The weekend as the thread and anchor read it.
        let view = live::live_weekend(&client, w.friday_date)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].t_f, "100");
        assert_eq!(view.rows[0].hit, Some(true));
        assert!(
            live::live_weekend(&client, NaiveDate::from_ymd_opt(2027, 1, 15).unwrap())
                .await
                .unwrap()
                .is_none()
        );

        // One anchor per weekend; a second is ignored.
        let a = live::Anchor {
            scheme: "wws-forecast-v1".into(),
            hash: "a".repeat(64),
            memo: "memo".into(),
            cluster: "devnet".into(),
            signature: "sig1".into(),
            payer: "payer".into(),
            anchored_at: utc(2027, 1, 11, 1, 30),
        };
        assert_eq!(live::insert_anchor(&client, view.id, &a).await.unwrap(), 1);
        let b = live::Anchor {
            signature: "sig2".into(),
            ..a.clone()
        };
        assert_eq!(live::insert_anchor(&client, view.id, &b).await.unwrap(), 0);
        let got = live::anchor_for(&client, view.id).await.unwrap().unwrap();
        assert_eq!(got.signature, "sig1");

        // The frozen forecast still can't be changed (N-1).
        assert!(client
            .execute("update forecasts set t_s = 1", &[])
            .await
            .is_err());
    }
    client
        .batch_execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}
