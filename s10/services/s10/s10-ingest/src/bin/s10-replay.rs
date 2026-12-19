//! Run once per closed segment. PostgreSQL's unique key is the resume point.
use s10_core::{config::S10Config, replay, PostgresRawStore};
use std::env;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let tenant = env::var("TENANT")?;
    let config = S10Config::from_env("s10-replay");
    replay::authorize(&tenant, &env::var("INGEST_KEY")?, &config.ingest_keys)?;
    let store = PostgresRawStore::connect(&env::var("DATABASE_URL")?).await?;
    let report = replay::restore(&store, &tenant, std::io::stdin().lock()).await?;
    println!("{}", serde_json::to_string(&report)?);
    anyhow::ensure!(
        report.rejected + report.unsupported == 0,
        "segment needs review"
    );
    Ok(())
}
