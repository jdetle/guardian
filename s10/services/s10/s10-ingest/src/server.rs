use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;
use tower_http::decompression::RequestDecompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use s10_core::cardinality::CardinalityGuard;
use s10_core::config::S10Config;
use s10_core::store::RawStore;
use s10_core::wal::WalWriter;

use crate::handlers;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<S10Config>,
    pub wal: WalWriter,
    pub store: Arc<dyn RawStore>,
    pub cardinality: CardinalityGuard,
}

/// Largest request body we accept, after decompression.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/ready", get(handlers::ready))
        // v2 unified envelope endpoint
        .route("/v2/envelopes", post(handlers::envelopes_v2))
        // v1 legacy adapters
        .route("/v1/track", post(handlers::track))
        .route("/v1/identify", post(handlers::identify))
        .route("/v1/bugs", post(handlers::bug_report))
        // Sentry DSN compat
        .route(
            "/api/:project_id/envelope/",
            post(handlers::sentry_envelope),
        )
        // OTLP: we check auth and store the payload, but don't parse it yet.
        .route("/v1/traces", post(handlers::otlp_ingest))
        .route("/v1/metrics", post(handlers::otlp_ingest))
        .route("/v1/logs", post(handlers::otlp_ingest))
        // Webhook source receiver
        .route(
            "/v2/sources/:source/webhook",
            post(handlers::source_webhook),
        )
        // These belong to s10-query. Here they just return 501.
        .route("/v1/timeseries", get(handlers::query_stub))
        .route("/v1/funnel", get(handlers::query_stub))
        .route("/v1/retention", get(handlers::query_stub))
        .route("/v1/breakdown", get(handlers::query_stub))
        .route("/v1/stickiness", get(handlers::query_stub))
        // Body extractors limit the size *after* decompression. (Without this,
        // axum quietly uses a 2 MiB default.) The outer limit caps the bytes on
        // the wire before we start decompressing.
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(RequestDecompressionLayer::new())
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub fn build_app_with_mocks(
    config: Arc<S10Config>,
    wal: WalWriter,
    store: Arc<dyn RawStore>,
) -> Router {
    let state = AppState {
        config,
        wal,
        store,
        cardinality: CardinalityGuard::new(),
    };
    build_router(state)
}
