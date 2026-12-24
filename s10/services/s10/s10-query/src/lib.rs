//! s10-query: the read API over everything s10 has ingested.
//!
//! The router lives here (not in `main.rs`) so tests can run the real routes
//! against an in-memory store.

use std::sync::Arc;

use axum::http::HeaderValue;
use axum::routing::{get, post};
use axum::Router;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

use s10_core::config::S10Config;
use s10_core::store::RawStore;

pub mod admin_logs;
pub mod handlers;
pub mod tenants_cache;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<S10Config>,
    pub store: Arc<dyn RawStore>,
    pub http_client: reqwest::Client,
    /// Off-request-path snapshot behind `/v1/admin/tenants`.
    pub tenants: Arc<tenants_cache::TenantsCache>,
}

impl AppState {
    /// State with a fresh tenants cache and HTTP client.
    pub fn new(config: S10Config, store: Arc<dyn RawStore>) -> Self {
        Self {
            config: Arc::new(config),
            store,
            http_client: reqwest::Client::new(),
            tenants: Arc::new(tenants_cache::TenantsCache::new()),
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/v1/timeseries", get(handlers::timeseries))
        .route("/v1/funnel", get(handlers::funnel))
        .route("/v1/retention", get(handlers::retention))
        .route("/v1/site-report", get(handlers::site_report))
        .route("/v1/breakdown", get(handlers::breakdown))
        .route("/v1/stickiness", get(handlers::stickiness))
        .route("/v1/llm/evals", get(handlers::eval_summary))
        .route("/v1/llm/cost", get(handlers::llm_cost))
        .route("/v1/llm/operation-metrics", get(handlers::llm_operations))
        .route("/v1/llm/generations", get(handlers::llm_generations))
        .route(
            "/v1/llm/generations/:signal_id",
            get(handlers::llm_generation_detail),
        )
        .route("/v1/llm/operations", get(handlers::llm_operation_lookup))
        .route("/v1/trace/:trace_id", get(handlers::trace_tree))
        .route("/v1/correlate", get(handlers::correlate))
        .route("/v1/metrics/aggregate", get(handlers::metrics_aggregate))
        .route("/v1/dimensions", get(handlers::dimensions))
        .route("/v1/bugs", get(handlers::bugs))
        .route("/v1/alerts", get(handlers::alerts))
        .route("/v1/issues", get(handlers::issues))
        .route("/v1/architecture", get(handlers::architecture))
        .route("/v1/files/evidence", get(handlers::file_evidence))
        .route("/v1/issues/production", post(handlers::production_issues))
        .route(
            "/v1/bug-occurrences/:signal_id",
            get(handlers::bug_occurrence),
        )
        .route(
            "/v1/tenant-daily-volume",
            get(handlers::tenant_daily_volume),
        )
        .route("/v1/issues/state", post(handlers::set_issue_state))
        .route("/v1/log-signals", get(handlers::log_signals))
        .route("/v1/logs", get(handlers::tenant_logs))
        .route("/v1/admin/query", post(handlers::admin_query))
        .route("/v1/admin/aggregate", post(handlers::admin_aggregate))
        .route("/v1/admin/tenants", get(handlers::admin_tenants))
        .route(
            "/v1/admin/envelope/:signal_id",
            get(handlers::admin_get_envelope),
        )
        .route("/v1/admin/rejections", get(handlers::admin_rejections))
        .route("/v1/admin/scrub-events", get(handlers::admin_scrub_events))
        .route("/v1/admin/logs", post(admin_logs::admin_logs))
        .route("/v2/releases", post(handlers::create_release))
        .route(
            "/v2/releases/:release_id/files",
            post(handlers::upload_release_file),
        )
        .layer(cors_layer())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Browsers never talk to s10-query directly (the console calls it from the
/// server), so CORS is off unless you list origins in `S10_QUERY_CORS_ORIGINS`
/// (comma-separated). It used to allow every origin, which isn't needed and
/// widens what a leaked key can do from someone else's web page.
fn cors_layer() -> CorsLayer {
    let origins: Vec<HeaderValue> = std::env::var("S10_QUERY_CORS_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|o| !o.is_empty())
        .filter_map(|o| o.parse().ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any)
}
