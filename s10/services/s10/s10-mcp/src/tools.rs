//! MCP tools. Each maps to one s10-query admin endpoint and runs as a role:
//! the `mode` argument if the call has one, else (for older clients that
//! still use sessions) the role chosen with `switch_mode`, else this
//! server's `max_role`. Lower roles get fewer tools and redacted data.

use std::collections::HashMap;
use std::sync::Arc;

use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::schemars;
use rmcp::service::RequestContext;
use rmcp::{tool, tool_handler, tool_router, ErrorData, RoleServer, ServerHandler};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::client::S10Client;
use crate::mode::{tools_for, ActiveMode, Mode};

tokio::task_local! {
    /// The mode the current tool call runs as, set by `call_tool`.
    static CALL_MODE: ActiveMode;
}

/// The mode for the tool call in progress.
fn current_mode() -> ActiveMode {
    CALL_MODE
        .try_with(Clone::clone)
        .expect("tools only run inside call_tool")
}

/// How long clients and gateways may cache `tools/list`. The list depends only
/// on this server's configuration, so it's the same for every caller.
const TOOL_LIST_TTL_MS: u64 = 60 * 60 * 1000;

/// The MCP server handler.
#[derive(Clone)]
pub struct S10Mcp {
    client: Arc<S10Client>,
    /// Default mode for older clients that use sessions and `switch_mode`.
    /// Stateless (2026-07-28) clients pass `mode` on each call instead.
    session_mode: Arc<RwLock<ActiveMode>>,
    /// The highest role this server's key may present.
    max_role: Mode,
}

impl S10Mcp {
    pub fn new(client: Arc<S10Client>, max_role: Mode) -> Self {
        Self {
            client,
            session_mode: Arc::new(RwLock::new(ActiveMode::new(max_role))),
            max_role,
        }
    }
}

fn to_err(e: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}

/// Render an s10-query JSON response as a tool result. Responses are dynamic,
/// so the JSON is returned as pretty-printed text content.
fn ok_json(value: Value) -> Result<CallToolResult, ErrorData> {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

/// Filters shared by `query_signals` and `aggregate_signals`.
#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
struct QuerySignalsParams {
    /// Restrict to one tenant (e.g. "rust-blog"). Omit to span all tenants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tenant_id: Option<String>,
    /// Signal kind: event | page | bug | metric | log | identify | group | span | alias | raw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    /// Exact event/signal name to match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Inclusive lower bound on ingest time, epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_ms: Option<i64>,
    /// Exclusive upper bound on ingest time, epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_ms: Option<i64>,
    /// Equality filters on whitelisted JSON paths. Not available to viewers.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    attribute_filters: HashMap<String, String>,
    /// Max rows returned (1-1000, default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<i64>,
    /// Sort by ingest time: "newest" (default) or "oldest".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    order: Option<String>,
    /// Optional mode handle from `switch_mode` (e.g. "viewer@rust-blog") to
    /// run this call as a lower role. Omit to use this server's default role.
    // Here so it shows in the tool's input schema; `call_tool` reads it from
    // the raw arguments before the tool runs.
    #[allow(dead_code)]
    #[serde(default, skip_serializing)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AggregateSignalsParams {
    /// Dimension to group counts on: tenant | kind | name | hour | day.
    group_by: String,
    #[serde(flatten)]
    filters: QuerySignalsParams,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
struct RecentBugsParams {
    /// Restrict to one tenant. Omit to span all tenants.
    #[serde(default)]
    tenant_id: Option<String>,
    /// Max bugs returned (1-1000, default 50).
    #[serde(default)]
    limit: Option<i64>,
    /// Optional mode handle from `switch_mode` (e.g. "viewer@rust-blog") to
    /// run this call as a lower role. Omit to use this server's default role.
    // Here so it shows in the tool's input schema; `call_tool` reads it from
    // the raw arguments before the tool runs.
    #[allow(dead_code)]
    #[serde(default, skip_serializing)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct GetBugContextParams {
    /// The signal_id of the bug signal to look up.
    signal_id: String,
    /// Time window in milliseconds around the bug's occurred_at for
    /// session/time-window correlation (default 300_000 = 5 minutes).
    #[serde(default)]
    window_ms: Option<i64>,
    /// Max context signals to return (1-1000, default 100).
    #[serde(default)]
    limit: Option<i64>,
    /// Optional mode handle from `switch_mode` (e.g. "viewer@rust-blog") to
    /// run this call as a lower role. Omit to use this server's default role.
    // Here so it shows in the tool's input schema; `call_tool` reads it from
    // the raw arguments before the tool runs.
    #[allow(dead_code)]
    #[serde(default, skip_serializing)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct GetLogsParams {
    /// The signal_id to correlate logs against.
    signal_id: String,
    /// Time window in milliseconds around the signal's occurred_at to search
    /// for matching container logs (default 60_000 = 1 minute).
    #[serde(default)]
    window_ms: Option<u64>,
    /// Tenant the signal belongs to. Required in operator mode.
    #[serde(default)]
    tenant_id: Option<String>,
    /// Optional mode handle from `switch_mode` (e.g. "viewer@rust-blog") to
    /// run this call as a lower role. Omit to use this server's default role.
    // Here so it shows in the tool's input schema; `call_tool` reads it from
    // the raw arguments before the tool runs.
    #[allow(dead_code)]
    #[serde(default, skip_serializing)]
    mode: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
struct ListTenantsParams {
    /// Optional mode handle from `switch_mode` (e.g. "viewer@rust-blog") to
    /// run this call as a lower role. Omit to use this server's default role.
    // Here so it shows in the tool's input schema; `call_tool` reads it from
    // the raw arguments before the tool runs.
    #[allow(dead_code)]
    #[serde(default, skip_serializing)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SwitchModeParams {
    /// Role to act as: operator | tenant_admin | viewer. Must be the same as or
    /// lower than this server's key role.
    role: String,
    /// Tenant to scope to — required when an operator switches to tenant_admin
    /// or viewer.
    #[serde(default)]
    tenant: Option<String>,
}

#[tool_router]
impl S10Mcp {
    /// Get a mode handle for acting as a lower role.
    #[tool(
        description = "Get a mode handle for acting as a lower role (operator -> tenant_admin -> \
                       viewer), to preview what that role can see. Pass the returned `mode` \
                       string as the `mode` argument of later calls. Dropping from operator \
                       to tenant_admin or viewer needs a tenant."
    )]
    async fn switch_mode(
        &self,
        Parameters(params): Parameters<SwitchModeParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let role = Mode::parse(&params.role).ok_or_else(|| {
            ErrorData::invalid_params(format!("unknown role: {}", params.role), None)
        })?;
        let mode = ActiveMode::resolve(role, params.tenant, self.max_role)
            .map_err(|e| ErrorData::invalid_params(e, None))?;
        // Older clients with a session also get it as their default from now on.
        *self.session_mode.write().await = mode.clone();
        ok_json(json!({
            "mode": mode.to_handle(),
            "active_role": mode.role.as_str(),
            "tenant": mode.tenant,
            "available_tools": tools_for(mode.role),
            "how_to_use": "pass this `mode` value as the `mode` argument on later tool calls",
        }))
    }

    /// List every tenant with trailing-24h signal counts and first/last-seen timestamps.
    #[tool(
        description = "List s10 tenants with signal counts over the trailing 24h \
                       (`count_window_ms` in the response) and first/last-seen timestamps."
    )]
    async fn list_tenants(
        &self,
        Parameters(_params): Parameters<ListTenantsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        let value = self.client.admin_tenants(&mode).await.map_err(to_err)?;
        ok_json(value)
    }

    /// Search recorded signal envelopes.
    #[tool(
        description = "Search s10 signal envelopes. Filter by tenant, kind, name, time range, \
                       and (above viewer role) whitelisted attribute paths."
    )]
    async fn query_signals(
        &self,
        Parameters(params): Parameters<QuerySignalsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        let body = serde_json::to_value(&params).map_err(|e| to_err(e.into()))?;
        let value = self.client.admin_query(&mode, body).await.map_err(to_err)?;
        ok_json(value)
    }

    /// Count signals grouped by a dimension.
    #[tool(
        description = "Aggregate s10 signal counts grouped by tenant, kind, name, hour, or day, \
                       with the same filters as query_signals. Without from_ms it counts the \
                       last 7 days; the returned window shows the range counted."
    )]
    async fn aggregate_signals(
        &self,
        Parameters(params): Parameters<AggregateSignalsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        let mut body = serde_json::to_value(&params.filters).map_err(|e| to_err(e.into()))?;
        body["group_by"] = json!(params.group_by);
        let value = self
            .client
            .admin_aggregate(&mode, body)
            .await
            .map_err(to_err)?;
        ok_json(value)
    }

    /// Fetch the most recent error/bug signals.
    #[tool(description = "Fetch the most recent s10 bug (error) signals, newest first.")]
    async fn recent_bugs(
        &self,
        Parameters(params): Parameters<RecentBugsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        let mut body = json!({
            "kind": "bug",
            "order": "newest",
            "limit": params.limit.unwrap_or(50),
        });
        if let Some(tenant) = params.tenant_id {
            body["tenant_id"] = json!(tenant);
        }
        let value = self.client.admin_query(&mode, body).await.map_err(to_err)?;
        ok_json(value)
    }

    /// Fetch a bug signal and all surrounding context signals correlated by
    /// trace_id (best), session_id (fallback), or time window (last resort).
    #[tool(
        description = "Fetch a bug signal and all surrounding context signals correlated by \
                       trace_id (best), session_id (fallback), or time window (last resort). \
                       Returns the bug, context signals, correlation method used, and a \
                       category/kind summary."
    )]
    async fn get_bug_context(
        &self,
        Parameters(params): Parameters<GetBugContextParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        // Caller-supplied; keep it between 0 and a day so the math below
        // can't overflow and a negative value can't flip the range.
        let window_ms = params.window_ms.unwrap_or(300_000).clamp(0, 86_400_000);
        let limit = params.limit.unwrap_or(100).clamp(1, 1000);

        // Step 1: fetch the bug envelope.
        let resp = self
            .client
            .admin_get_envelope(&mode, &params.signal_id)
            .await
            .map_err(to_err)?;

        let bug_envelope = match resp.get("envelope") {
            Some(env) => env.clone(),
            None => {
                return ok_json(
                    json!({ "error": "signal_not_found", "signal_id": params.signal_id }),
                );
            }
        };

        // Step 2: verify kind is "bug".
        let kind = bug_envelope
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if kind != "bug" {
            return ok_json(json!({
                "error": "signal_not_a_bug",
                "signal_id": params.signal_id,
                "kind": kind,
            }));
        }

        // Step 3: extract correlation keys from the envelope.
        let trace_id = bug_envelope
            .pointer("/trace_context/trace_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let session_id = bug_envelope
            .pointer("/identity/session_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let tenant_id = bug_envelope
            .get("tenant_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned);

        // Parse occurred_at (or ingested_at) to epoch ms for time-window math.
        let occurred_at_ms: Option<i64> = bug_envelope
            .get("occurred_at")
            .or_else(|| bug_envelope.get("ingested_at"))
            .and_then(|v| v.as_str())
            .and_then(|s| {
                // RFC3339 string → epoch ms via chrono
                s.parse::<chrono::DateTime<chrono::Utc>>()
                    .ok()
                    .map(|dt| dt.timestamp_millis())
            });

        // Step 4: build and execute the context query.
        let (correlation, context_rows) = {
            if let Some(tid) = &trace_id {
                // Best: correlate by trace_id (unbounded by time, same trace).
                let mut body = json!({
                    "attribute_filters": { "trace_context.trace_id": tid },
                    "order": "oldest",
                    "limit": limit,
                });
                if let Some(ref t) = tenant_id {
                    body["tenant_id"] = json!(t);
                }
                let rows = self.client.admin_query(&mode, body).await.map_err(to_err)?;
                ("trace_id", rows)
            } else if let Some(sid) = &session_id {
                // Fallback: correlate by session_id within the time window.
                let mut body = json!({
                    "attribute_filters": { "identity.session_id": sid },
                    "order": "oldest",
                    "limit": limit,
                });
                if let Some(ref t) = tenant_id {
                    body["tenant_id"] = json!(t);
                }
                if let Some(occ) = occurred_at_ms {
                    body["from_ms"] = json!(occ.saturating_sub(window_ms));
                    body["to_ms"] = json!(occ.saturating_add(window_ms));
                }
                let rows = self.client.admin_query(&mode, body).await.map_err(to_err)?;
                ("session_id", rows)
            } else {
                // Last resort: time window only.
                let mut body = json!({
                    "order": "oldest",
                    "limit": limit,
                });
                if let Some(ref t) = tenant_id {
                    body["tenant_id"] = json!(t);
                }
                if let Some(occ) = occurred_at_ms {
                    body["from_ms"] = json!(occ.saturating_sub(window_ms));
                    body["to_ms"] = json!(occ.saturating_add(window_ms));
                }
                let rows = self.client.admin_query(&mode, body).await.map_err(to_err)?;
                ("time_window", rows)
            }
        };

        // Step 5: extract the rows array and exclude the bug signal itself.
        let empty_vec = Vec::<Value>::new();
        let all_rows = context_rows
            .get("rows")
            .and_then(|v| v.as_array())
            .unwrap_or(&empty_vec);

        let context_signals: Vec<&Value> = all_rows
            .iter()
            .filter(|row| {
                row.get("signal_id")
                    .and_then(|v| v.as_str())
                    .map(|id| id != params.signal_id)
                    .unwrap_or(true)
            })
            .collect();

        // Step 6: build summary breakdown.
        let mut category_breakdown: HashMap<String, i64> = HashMap::new();
        let mut kind_breakdown: HashMap<String, i64> = HashMap::new();
        for row in &context_signals {
            let env = row.get("envelope").unwrap_or(row);
            let cat = env
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let knd = env
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            *category_breakdown.entry(cat).or_default() += 1;
            *kind_breakdown.entry(knd).or_default() += 1;
        }

        // Step 7: correlated container logs, if the tenant has a log source.
        // Logs are a nice-to-have here, so a failure leaves them out, but we
        // log why instead of hiding it (that's how get_logs 401'd unnoticed).
        let logs_value: Option<Value> = match self
            .client
            .tenant_logs(&mode, &params.signal_id, None, tenant_id.as_deref())
            .await
        {
            Ok(v) => Some(v),
            Err(e) if e.to_string().contains("no_log_source") => None,
            Err(e) => {
                tracing::warn!(error = %e, "get_bug_context: logs unavailable");
                None
            }
        };

        // Step 8: return the full result.
        let mut result = json!({
            "bug": bug_envelope,
            "context_signals": context_signals,
            "correlation": correlation,
            "summary": {
                "category_breakdown": category_breakdown,
                "kind_breakdown": kind_breakdown,
                "total": context_signals.len(),
            },
        });
        if let Some(logs) = logs_value {
            result["logs"] = logs;
        }
        ok_json(result)
    }

    /// Fetch Azure Monitor container console logs correlated to a signal by time window.
    #[tool(
        description = "Fetch Azure Monitor ContainerApp console logs correlated to a signal_id \
                       by time window. Requires the tenant to have a Log Analytics workspace \
                       configured. Returns log lines with PII scrubbed."
    )]
    async fn get_logs(
        &self,
        Parameters(params): Parameters<GetLogsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mode = current_mode();
        let value = self
            .client
            .tenant_logs(
                &mode,
                &params.signal_id,
                params.window_ms,
                params.tenant_id.as_deref(),
            )
            .await
            .map_err(to_err)?;
        ok_json(value)
    }
}

#[tool_handler(router = Self::tool_router())]
impl ServerHandler for S10Mcp {
    fn get_info(&self) -> ServerConfig {
        // ServerConfig is #[non_exhaustive], so start from the default.
        #[allow(clippy::field_reassign_with_default)]
        let mut info = ServerConfig::default();
        info.server_info = Implementation::new("s10-mcp", env!("CARGO_PKG_VERSION"));
        // The tool list never changes while the server runs.
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.instructions = Some(
            "Query s10 analytics. To see what a lower role sees, call switch_mode and \
             pass the `mode` it returns on later calls."
                .to_string(),
        );
        info
    }

    /// Every tool this server's highest role can use, in a fixed order. The
    /// list doesn't depend on the caller (2026-07-28 forbids per-connection
    /// lists); a call made in a lower `mode` is checked in `call_tool`.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let allowed = tools_for(self.max_role);
        let mut tools: Vec<_> = Self::tool_router()
            .list_all()
            .into_iter()
            .filter(|t| allowed.contains(&t.name.as_ref()))
            .collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        let mut result = ListToolsResult::with_all_items(tools);
        result.ttl_ms = Some(TOOL_LIST_TTL_MS);
        result.cache_scope = Some(CacheScope::Public);
        Ok(result)
    }

    /// Work out the mode for this call, refuse tools that mode can't use, then
    /// run the tool with the mode in scope.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let requested = request
            .arguments
            .as_ref()
            .and_then(|args| args.get("mode"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());
        let mode = match requested {
            Some(handle) => ActiveMode::from_handle(handle, self.max_role)
                .map_err(|e| ErrorData::invalid_params(e, None))?,
            None => self.session_mode.read().await.clone(),
        };
        let name = request.name.to_string();
        if !tools_for(mode.role).contains(&name.as_str()) {
            return Err(ErrorData::invalid_request(
                format!("tool '{name}' is not available as {}", mode.role.as_str()),
                None,
            ));
        }
        let tcc = ToolCallContext::new(self, request, context);
        CALL_MODE.scope(mode, Self::tool_router().call(tcc)).await
    }
}
