//! s10-mcp — a streamable-HTTP MCP server that exposes the s10-query admin
//! API as MCP tools. One cross-tenant admin key fronts every tool call.

mod client;
mod config;
mod inbound_auth;
mod mode;
#[cfg(test)]
mod protocol_tests;
mod tools;

use std::sync::Arc;

use anyhow::Result;
use axum::routing::get;
use axum::Router;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::client::S10Client;
use crate::config::McpConfig;
use crate::tools::S10Mcp;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("s10_mcp=info,rmcp=info")),
        )
        .init();

    let cfg = McpConfig::from_env()?;
    println!("==> s10-mcp starting; s10-query at {}", cfg.query_url);

    let client = Arc::new(S10Client::new(cfg.query_url.clone(), cfg.admin_key.clone()));
    match client.health().await {
        Ok(()) => println!("✔  s10-query reachable"),
        Err(e) => println!("✘  s10-query health check failed: {e}"),
    }

    let app = router(&cfg, client);

    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("==> s10-mcp listening on {addr} (MCP endpoint: /mcp)");
    axum::serve(listener, app).await?;
    Ok(())
}

/// The HTTP app: `/health` (open) and `/mcp` (key-checked when keys are set).
pub fn router(cfg: &McpConfig, client: Arc<S10Client>) -> Router {
    // Clients on MCP 2026-07-28 are served statelessly: no initialize, no
    // session, each request stands alone. Older clients still get a session
    // (one handler per session) unless S10_MCP_STATELESS turns that off.
    let mut http_cfg = StreamableHttpServerConfig::default();
    if cfg.stateless {
        // 2026-07-28 clients are always served without sessions. This also
        // stops offering sessions to older clients.
        http_cfg.legacy_session_mode = false;
        http_cfg.json_response = true;
        println!("==> stateless mode: no MCP sessions for any client");
    }
    if !cfg.allowed_hosts.is_empty() {
        http_cfg = http_cfg.with_allowed_hosts(cfg.allowed_hosts.clone());
    }

    let mcp_client = client;
    let max_role = cfg.max_role;
    let service = StreamableHttpService::new(
        move || Ok(S10Mcp::new(mcp_client.clone(), max_role)),
        Arc::new(LocalSessionManager::default()),
        http_cfg,
    );

    let keys = inbound_auth::InboundKeys::new(cfg.inbound_keys.clone());
    if keys.is_enabled() {
        println!(
            "✔  /mcp requires a bearer key ({} configured)",
            cfg.inbound_keys.len()
        );
    } else {
        println!(
            "⚠  S10_MCP_INBOUND_KEYS is not set: anyone who can reach /mcp can read every tenant"
        );
    }

    // /health stays open for load balancer and ECS health checks.
    let mcp =
        Router::new()
            .route_service("/mcp", service)
            .layer(axum::middleware::from_fn_with_state(
                keys,
                inbound_auth::require_key,
            ));
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .merge(mcp)
}
