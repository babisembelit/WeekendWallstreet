//! Lists the tables and applied migrations in the current schema, and any
//! scratch schemas the integration test failed to drop.
//!
//!     cargo run -p wws-db --example inspect

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
    let client = wws_db::connect(&std::env::var("DATABASE_URL")?).await?;

    for r in client
        .query(
            "select table_name from information_schema.tables
             where table_schema = current_schema() order by 1",
            &[],
        )
        .await?
    {
        println!("table      {}", r.get::<_, String>(0));
    }
    for r in client
        .query(
            "select version, name, applied_at::text from schema_migrations order by version",
            &[],
        )
        .await?
    {
        println!(
            "migration  {:04}_{} at {}",
            r.get::<_, i32>(0),
            r.get::<_, String>(1),
            r.get::<_, String>(2)
        );
    }
    for r in client
        .query(
            "select schema_name from information_schema.schemata
             where schema_name like 'wws_test_%'",
            &[],
        )
        .await?
    {
        println!("leftover   {}", r.get::<_, String>(0));
    }
    for r in client
        .query(
            "select source, count(*) from raw_responses group by 1 order by 1",
            &[],
        )
        .await?
    {
        println!(
            "raw        {}: {} rows",
            r.get::<_, String>(0),
            r.get::<_, i64>(1)
        );
    }
    Ok(())
}
