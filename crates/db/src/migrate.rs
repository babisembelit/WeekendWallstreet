//! Forward-only migrations embedded from `/migrations`. Each runs in its own
//! transaction and is recorded with a checksum, so an edited migration is caught.

use sha2::{Digest, Sha256};
use tokio_postgres::Client;

use crate::{Error, Result};

/// (version, name, sql), in order. Add new files here; never edit applied ones.
pub const MIGRATIONS: &[(i32, &str, &str)] = &[
    (1, "init", include_str!("../../../migrations/0001_init.sql")),
    (
        2,
        "pool_reserve",
        include_str!("../../../migrations/0002_pool_reserve.sql"),
    ),
    (
        3,
        "token_outcome",
        include_str!("../../../migrations/0003_token_outcome.sql"),
    ),
    (
        4,
        "live_results",
        include_str!("../../../migrations/0004_live_results.sql"),
    ),
    (
        5,
        "remove_equity_data",
        include_str!("../../../migrations/0005_remove_equity_data.sql"),
    ),
    (
        6,
        "pool_history",
        include_str!("../../../migrations/0006_pool_history.sql"),
    ),
    (
        7,
        "forecast_anchors",
        include_str!("../../../migrations/0007_forecast_anchors.sql"),
    ),
];

#[derive(Debug, PartialEq, Eq)]
pub struct Applied {
    pub version: i32,
    pub name: &'static str,
}

fn checksum(sql: &str) -> String {
    Sha256::digest(sql.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Applies pending migrations in the client's current `search_path`.
/// Returns the ones applied by this call (empty when up to date).
pub async fn migrate(client: &mut Client) -> Result<Vec<Applied>> {
    client
        .batch_execute(
            "create table if not exists schema_migrations (
                version     integer primary key,
                name        text not null,
                checksum    text not null,
                applied_at  timestamptz not null default now()
            )",
        )
        .await?;

    let mut applied = Vec::new();
    for &(version, name, sql) in MIGRATIONS {
        let sum = checksum(sql);
        let tx = client.transaction().await?;
        // Serialize concurrent runners (e.g. two CI jobs) on this transaction.
        tx.batch_execute("lock table schema_migrations in exclusive mode")
            .await?;
        let existing = tx
            .query_opt(
                "select checksum from schema_migrations where version = $1",
                &[&version],
            )
            .await?;
        match existing {
            Some(row) => {
                let db_sum: String = row.get(0);
                if db_sum != sum {
                    return Err(Error::MigrationChanged {
                        version,
                        applied: db_sum,
                        current: sum,
                    });
                }
                tx.rollback().await?;
            }
            None => {
                tx.batch_execute(sql).await?;
                tx.execute(
                    "insert into schema_migrations (version, name, checksum) values ($1, $2, $3)",
                    &[&version, &name, &sum],
                )
                .await?;
                tx.commit().await?;
                applied.push(Applied { version, name });
            }
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_increasing_and_unique() {
        let v: Vec<i32> = MIGRATIONS.iter().map(|m| m.0).collect();
        assert!(v.windows(2).all(|w| w[0] < w[1]), "{v:?}");
        assert_eq!(v.first(), Some(&1));
    }
}
