//! s10-mcp — a streamable-HTTP MCP server that exposes the s10-query admin
//! API as MCP tools. One cross-tenant admin key fronts every tool call.

mod client;
mod config;
mod mode;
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

    // Stateful sessions: the active role is per-session state that `switch_mode`
    // mutates, so each session needs its own service instance.
    let mut http_cfg = StreamableHttpServerConfig::default();
    if !cfg.allowed_hosts.is_empty() {
        http_cfg = http_cfg.with_allowed_hosts(cfg.allowed_hosts.clone());
    }

    let mcp_client = client.clone();
    let max_role = cfg.max_role;
    let service = StreamableHttpService::new(
        move || Ok(S10Mcp::new(mcp_client.clone(), max_role)),
        Arc::new(LocalSessionManager::default()),
        http_cfg,
    );

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route_service("/mcp", service);

    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("==> s10-mcp listening on {addr} (MCP endpoint: /mcp)");
    axum::serve(listener, app).await?;
    Ok(())
}
