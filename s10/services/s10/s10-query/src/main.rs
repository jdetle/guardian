use std::net::SocketAddr;
use std::sync::Arc;

use s10_core::config::S10Config;
use s10_core::pg_store::{run_migrations, PostgresRawStore};
use s10_core::store::RawStore;
use s10_query::{build_router, tenants_cache, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _telemetry = s10_core::observability::init("s10-query", false);

    let config = S10Config::from_env("s10-query");

    let store = PostgresRawStore::connect(&config.database_url).await?;
    // Explicit maintenance mode. Concurrent builds cannot run inside a
    // migration transaction and must not delay ordinary replica startup.
    if std::env::args().nth(1).as_deref() == Some("--index-reports") {
        for statement in include_str!("report_indexes.sql")
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sqlx::query(statement).execute(store.pool()).await?;
            tracing::info!("report index ready: {}", statement);
        }
        // Retention looks back at most 90 days; copy one more for the margin.
        let now_ms = chrono::Utc::now().timestamp_millis();
        store
            .build_event_identities(now_ms - 91 * 86_400_000, now_ms)
            .await?;
        tracing::info!("event identities ready");
        return Ok(());
    }
    run_migrations(store.pool()).await?;
    store.ping().await?;

    if config.query_keys.is_empty() && config.admin_keys.is_empty() && config.rbac_keys.is_empty() {
        tracing::warn!("no query, admin or RBAC keys configured; every /v1 route will return 401");
    }
    tracing::info!("s10-query starting");

    let store: Arc<dyn RawStore> = Arc::new(store);
    let state = AppState::new(config.clone(), store.clone());
    state
        .tenants
        .clone()
        .spawn_refresher(store, tenants_cache::REFRESH_INTERVAL);

    let app = build_router(state);
    let addr: SocketAddr = format!("{}:{}", config.host, config.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "s10-query listening");
    axum::serve(listener, app).await?;
    Ok(())
}
