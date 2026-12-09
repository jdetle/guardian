//! Runtime configuration for the s10 MCP server, loaded from environment.

use std::env;

use anyhow::{bail, Result};

use crate::mode::Mode;

#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Base URL of the s10-query service (no trailing slash required).
    pub query_url: String,
    /// Cross-tenant admin key, sent as `Authorization: Bearer ...` to s10-query.
    pub admin_key: String,
    pub host: String,
    pub port: u16,
    /// `Host` header values accepted by the streamable-HTTP transport. Empty
    /// keeps the rmcp default (loopback only) — set this when deployed behind
    /// a gateway so the public hostname is accepted.
    pub allowed_hosts: Vec<String>,
    /// The highest role this server's key may present. A session starts here
    /// and `switch_mode` can only move to an equal or lower role. Defaults to
    /// `operator`; set `S10_MCP_MAX_ROLE` lower if the key is tenant-scoped.
    pub max_role: Mode,
}

impl McpConfig {
    pub fn from_env() -> Result<Self> {
        let admin_key = match env::var("S10_MCP_ADMIN_KEY") {
            Ok(k) if !k.trim().is_empty() => k,
            _ => bail!("S10_MCP_ADMIN_KEY is required and must be non-empty"),
        };
        Ok(Self {
            query_url: env::var("S10_QUERY_URL")
                .unwrap_or_else(|_| "http://localhost:8080".to_string()),
            admin_key,
            host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            port: env::var("PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(8080),
            allowed_hosts: env::var("S10_MCP_ALLOWED_HOSTS")
                .ok()
                .map(|s| {
                    s.split(',')
                        .map(|h| h.trim().to_string())
                        .filter(|h| !h.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            max_role: match env::var("S10_MCP_MAX_ROLE") {
                Ok(raw) => match Mode::parse(&raw) {
                    Some(m) => m,
                    None => bail!("S10_MCP_MAX_ROLE must be operator|tenant_admin|viewer"),
                },
                Err(_) => Mode::Operator,
            },
        })
    }
}
