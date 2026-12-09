use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;

use s10_core::cardinality::CardinalityGuard;
use s10_core::config::S10Config;
use s10_core::pg_store::{run_migrations, PostgresRawStore};
use s10_core::store::RawStore as _;
use s10_core::wal::WalWriter;

use s10_ingest::server::{build_router, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Tracing + Sentry. `scrub_logs = true` routes the fmt layer through the
    // PII scrub used for envelope bodies (an accidentally-logged Authorization
    // header becomes [REDACTED:auth_header] before the line leaves the process).
    let _telemetry = s10_core::observability::init("s10-ingest", true);

    let config = S10Config::from_env("s10-ingest");

    if config.ingest_keys.is_empty() {
        tracing::warn!("SINGULARITY_INGEST_KEYS is empty — all ingest routes return 401");
    }

    let wal = WalWriter::from_env();
    wal.ping().await.context("WAL not writable at startup")?;

    let store = PostgresRawStore::connect(&config.database_url)
        .await
        .context("connect to Postgres")?;
    run_migrations(store.pool())
        .await
        .context("Postgres migrations failed at startup")?;
    store
        .ping()
        .await
        .context("Postgres ping failed at startup")?;

    let state = AppState {
        config: Arc::new(config.clone()),
        wal,
        store: Arc::new(store),
        cardinality: CardinalityGuard::new(),
    };

    let app = build_router(state);

    let addr: SocketAddr = format!("{}:{}", config.host, config.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "s10-ingest listening");
    axum::serve(listener, app).await?;
    Ok(())
}
