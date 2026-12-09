use std::collections::{HashMap, HashSet};
use std::env;
use std::str::FromStr;

use serde::Deserialize;

/// One RBAC key: a bearer key bound to a tenant and a role. Configured as a
/// JSON array in `SINGULARITY_RBAC_KEYS`.
#[derive(Debug, Clone, Deserialize)]
pub struct RbacKeyEntry {
    /// Opaque bearer token presented in the `Authorization` header.
    pub key: String,
    /// Tenant this key is scoped to.
    pub tenant: String,
    /// `"tenant_admin"` or `"viewer"`.
    pub role: String,
    /// For viewers: the `identity.distinct_id` the holder owns. Their own
    /// signals are returned in full; everyone else's are anonymized.
    #[serde(default)]
    pub subject: Option<String>,
}

/// Runtime configuration loaded from environment variables.
#[derive(Debug, Clone, Default)]
pub struct S10Config {
    /// Postgres connection string (required). e.g. postgres://user:pass@host/db
    pub database_url: String,
    pub otlp_endpoint: String,
    pub service_name: String,
    pub environment: String,
    pub host: String,
    pub port: u16,
    /// tenant_id → ingest bearer key mapping (SINGULARITY_INGEST_KEYS=tenant1:key1,tenant2:key2)
    pub ingest_keys: HashMap<String, String>,
    /// tenant_id → query bearer key mapping (SINGULARITY_QUERY_KEYS=tenant1:key1,tenant2:key2)
    pub query_keys: HashMap<String, String>,
    /// Cross-tenant admin bearer keys (SINGULARITY_ADMIN_KEYS=key1,key2). No tenant binding —
    /// a holder may query every tenant's data.
    pub admin_keys: HashSet<String>,
    /// Tenant-scoped RBAC keys (SINGULARITY_RBAC_KEYS, a JSON array). Each grants
    /// the `tenant_admin` or `viewer` role within one tenant.
    pub rbac_keys: Vec<RbacKeyEntry>,
    /// tenant_id → Azure Monitor Log Analytics workspace_id mapping.
    /// Parsed from AZURE_MONITOR_WORKSPACE_MAP=tenant1=wsid1,tenant2=wsid2.
    /// An absent env var defaults to an empty map (endpoint returns no_log_source).
    pub azure_monitor_workspace_map: HashMap<String, String>,
    /// When true, s10-query gets a bearer token from managed identity. When
    /// false, it uses azure_monitor_api_key if that's set.
    pub azure_monitor_use_managed_identity: bool,
    /// Static API key for Azure Monitor Logs, used when azure_monitor_use_managed_identity
    /// is false. Set via AZURE_MONITOR_API_KEY.
    pub azure_monitor_api_key: Option<String>,
}

impl S10Config {
    pub fn from_env(service_name: &str) -> Self {
        Self {
            database_url: env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://s10:s10@localhost:5432/s10".to_string()),
            otlp_endpoint: env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .unwrap_or_else(|_| "http://localhost:4317".to_string()),
            service_name: service_name.to_string(),
            environment: env::var("ENVIRONMENT").unwrap_or_else(|_| "production".to_string()),
            host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            port: env::var("PORT")
                .unwrap_or_else(|_| "8080".to_string())
                .parse()
                .unwrap_or(8080),
            ingest_keys: parse_key_map("SINGULARITY_INGEST_KEYS"),
            query_keys: parse_key_map("SINGULARITY_QUERY_KEYS"),
            admin_keys: parse_key_set("SINGULARITY_ADMIN_KEYS"),
            rbac_keys: parse_rbac_keys("SINGULARITY_RBAC_KEYS"),
            azure_monitor_workspace_map: parse_workspace_map("AZURE_MONITOR_WORKSPACE_MAP"),
            azure_monitor_use_managed_identity: env::var("AZURE_MONITOR_USE_MSI")
                .ok()
                .and_then(|v| bool::from_str(v.trim()).ok())
                .unwrap_or(false),
            azure_monitor_api_key: env::var("AZURE_MONITOR_API_KEY")
                .ok()
                .filter(|v| !v.is_empty()),
        }
    }
}

/// Parse a JSON array of [`RbacKeyEntry`]. If it's malformed we log it and
/// use an empty list, so a typo can never give anyone more access.
fn parse_rbac_keys(env_var: &str) -> Vec<RbacKeyEntry> {
    let raw = env::var(env_var).unwrap_or_default();
    if raw.trim().is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<Vec<RbacKeyEntry>>(&raw) {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("invalid {env_var}: {e} — ignoring all RBAC keys");
            Vec::new()
        }
    }
}

/// Parse "key1,key2,key3" → HashSet<key>. Used for cross-tenant admin keys.
fn parse_key_set(env_var: &str) -> HashSet<String> {
    env::var(env_var)
        .unwrap_or_default()
        .split(',')
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect()
}

/// Parse "tenant1:key1,tenant2:key2" → HashMap<tenant, key>
fn parse_key_map(env_var: &str) -> HashMap<String, String> {
    env::var(env_var)
        .unwrap_or_default()
        .split(',')
        .filter_map(|pair| {
            let mut parts = pair.trim().splitn(2, ':');
            let tenant = parts.next()?.trim().to_string();
            let key = parts.next()?.trim().to_string();
            if tenant.is_empty() || key.is_empty() {
                return None;
            }
            Some((tenant, key))
        })
        .collect()
}

/// Parse "tenant1=wsid1,tenant2=wsid2" → HashMap<tenant, workspace_id>.
/// Used for AZURE_MONITOR_WORKSPACE_MAP. Returns an empty map if the env var
/// is absent — callers treat a missing entry as no_log_source (not an error).
fn parse_workspace_map(env_var: &str) -> HashMap<String, String> {
    env::var(env_var)
        .unwrap_or_default()
        .split(',')
        .filter_map(|pair| {
            let mut parts = pair.trim().splitn(2, '=');
            let tenant = parts.next()?.trim().to_string();
            let wsid = parts.next()?.trim().to_string();
            if tenant.is_empty() || wsid.is_empty() {
                return None;
            }
            Some((tenant, wsid))
        })
        .collect()
}
