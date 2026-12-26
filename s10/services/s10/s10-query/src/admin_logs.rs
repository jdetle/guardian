//! /v1/admin/logs: a fixed set of KQL queries against Azure Monitor Logs.
//!
//! Shows Container App stdout, Activity Log errors and service traces from the
//! platform Log Analytics workspace. Uses the same AZURE_MONITOR_USE_MSI /
//! AZURE_MONITOR_WORKSPACE_MAP settings as /v1/logs.
//!
//! Decisions:
//! - Admins only. The whole endpoint requires `authenticate_admin`.
//! - The workspace is the `_platform` entry in AZURE_MONITOR_WORKSPACE_MAP.
//!   If it isn't set we return `no_log_source` (404).
//! - Every log message goes through `s10_core::scrub::scrub` before it's
//!   returned, so IPs, hashes, emails and tokens don't leak out.
//! - Only the queries in the enum can run. There is no free-form KQL here. If
//!   we ever want that, it should be a separate handler with stricter auth.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use s10_core::auth::authenticate_admin;

use crate::AppState;

/// Curated query identifiers. Each maps to a KQL template parameterized by
/// `hours` (lookback) and optionally `service` (Container App name).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdminLogQueryId {
    /// Recent ContainerApp stdout, optionally filtered to one container.
    ContainerAppStdout,
    /// ContainerApp stdout filtered to lines matching error|panic|exception|traceback.
    ContainerAppErrors,
    /// Azure Resource Manager activity log entries with non-success status.
    ActivityLogErrors,
    /// AppTraces (App Insights) recent entries, useful for distributed traces.
    AppTraces,
}

#[derive(Debug, Deserialize)]
pub struct AdminLogsRequest {
    pub query_id: AdminLogQueryId,
    /// Lookback window in hours. Default 24, max 168 (7 days).
    #[serde(default)]
    pub hours: Option<u32>,
    /// Container App name filter (e.g., `ca-s10-query`). Applies to
    /// ContainerAppStdout + ContainerAppErrors. Ignored for the others.
    #[serde(default)]
    pub service: Option<String>,
    /// Row cap. Default 200, max 1000.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Build the KQL for one of the fixed queries. The only caller input that ends
/// up in the string is `service`, and it's stripped down to letters, digits,
/// `-` and `_` first, then used as a quoted literal in `==`.
fn build_kql(req: &AdminLogsRequest) -> String {
    let hours = req.hours.unwrap_or(24).clamp(1, 168);
    let limit = req.limit.unwrap_or(200).clamp(1, 1000);
    let service = req
        .service
        .as_deref()
        .map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    let svc_clause = match (&req.query_id, service) {
        (AdminLogQueryId::ContainerAppStdout | AdminLogQueryId::ContainerAppErrors, Some(name)) => {
            format!("| where ContainerName_s == \"{name}\" ")
        }
        _ => String::new(),
    };

    match req.query_id {
        AdminLogQueryId::ContainerAppStdout => format!(
            "ContainerAppConsoleLogs_CL \
             | where TimeGenerated > ago({hours}h) \
             {svc_clause}\
             | project TimeGenerated, ContainerName_s, Log_s \
             | order by TimeGenerated desc \
             | take {limit}"
        ),
        AdminLogQueryId::ContainerAppErrors => format!(
            "ContainerAppConsoleLogs_CL \
             | where TimeGenerated > ago({hours}h) \
             {svc_clause}\
             | where Log_s matches regex @\"(?i)(error|panic|exception|traceback|fatal|missing in the resolved migrations)\" \
             | project TimeGenerated, ContainerName_s, Log_s \
             | order by TimeGenerated desc \
             | take {limit}"
        ),
        AdminLogQueryId::ActivityLogErrors => format!(
            "AzureActivity \
             | where TimeGenerated > ago({hours}h) \
             | where ActivityStatusValue != \"Success\" and ActivityStatusValue != \"Started\" \
             | project TimeGenerated, Caller, OperationNameValue, ActivityStatusValue, ResourceId, Properties \
             | order by TimeGenerated desc \
             | take {limit}"
        ),
        AdminLogQueryId::AppTraces => format!(
            "AppTraces \
             | where TimeGenerated > ago({hours}h) \
             | project TimeGenerated, AppRoleName, SeverityLevel, Message \
             | order by TimeGenerated desc \
             | take {limit}"
        ),
    }
}

/// Column projection for the response row. Each query has its own column set;
/// we name them here so the UI can render any query result generically.
fn columns_for(q: AdminLogQueryId) -> &'static [&'static str] {
    match q {
        AdminLogQueryId::ContainerAppStdout | AdminLogQueryId::ContainerAppErrors => {
            &["time", "service", "message"]
        }
        AdminLogQueryId::ActivityLogErrors => &[
            "time",
            "caller",
            "operation",
            "status",
            "resource_id",
            "properties",
        ],
        AdminLogQueryId::AppTraces => &["time", "service", "severity", "message"],
    }
}

/// Which columns to PII-scrub (string-typed and potentially containing user data).
fn scrub_columns_for(q: AdminLogQueryId) -> &'static [usize] {
    match q {
        AdminLogQueryId::ContainerAppStdout | AdminLogQueryId::ContainerAppErrors => &[2], // message
        AdminLogQueryId::ActivityLogErrors => &[1, 5], // caller (UPN/UUID), properties (JSON blob)
        AdminLogQueryId::AppTraces => &[3],            // message
    }
}

pub async fn admin_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AdminLogsRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if !authenticate_admin(&headers, &state.config.admin_keys) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        ));
    }

    // Workspace lookup: the platform workspace is keyed by `_platform`.
    let workspace_id = state
        .config
        .azure_monitor_workspace_map
        .get("_platform")
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "no_log_source" })),
            )
        })?;

    let bearer = if state.config.azure_monitor_use_managed_identity {
        crate::handlers::get_msi_token(&state.http_client, "https://api.loganalytics.io/")
            .await
            .map_err(|e| {
                // Getting a token from managed identity failed. That's an
                // upstream problem we handle, not a bug here, so log at warn:
                // Sentry keeps a breadcrumb instead of raising an event. Same
                // as the request/parse failures below.
                tracing::warn!(error = %e, "MSI token fetch failed for admin_logs");
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": "log_source_auth_error" })),
                )
            })?
    } else {
        state
            .config
            .azure_monitor_api_key
            .clone()
            .unwrap_or_default()
    };

    let kql = build_kql(&req);
    let url = format!("https://api.loganalytics.io/v1/workspaces/{workspace_id}/query");

    let resp = state
        .http_client
        .post(&url)
        .bearer_auth(&bearer)
        .header("Content-Type", "application/json")
        .json(&json!({ "query": kql }))
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "Azure Monitor request failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "log_source_degraded" })),
            )
        })?;

    let status = resp.status();
    if status == 401 || status == 403 {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_auth_error" })),
        ));
    }
    if !status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_degraded", "upstream_status": status.as_u16() })),
        ));
    }

    let body: Value = resp.json().await.map_err(|e| {
        tracing::warn!(error = %e, "Azure Monitor response parse failed");
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_degraded" })),
        )
    })?;

    let raw_rows = body
        .pointer("/tables/0/rows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let cols = columns_for(req.query_id);
    let scrub_idx = scrub_columns_for(req.query_id);

    let rows: Vec<Value> = raw_rows
        .iter()
        .filter_map(|row| {
            let arr = row.as_array()?;
            let mut obj = serde_json::Map::new();
            for (i, col) in cols.iter().enumerate() {
                let raw = arr.get(i).cloned().unwrap_or(Value::Null);
                let value = if scrub_idx.contains(&i) {
                    let s = match &raw {
                        Value::String(s) => s.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    Value::String(s10_core::scrub::scrub(&s))
                } else {
                    raw
                };
                obj.insert((*col).to_string(), value);
            }
            Some(Value::Object(obj))
        })
        .collect();

    Ok(Json(json!({
        "query_id": req.query_id,
        "workspace_id": workspace_id,
        "row_count": rows.len(),
        "rows": rows,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(
        q: AdminLogQueryId,
        hours: Option<u32>,
        service: Option<&str>,
        limit: Option<u32>,
    ) -> AdminLogsRequest {
        AdminLogsRequest {
            query_id: q,
            hours,
            service: service.map(|s| s.to_string()),
            limit,
        }
    }

    #[test]
    fn kql_clamps_hours_into_one_to_one_week() {
        // 0 is below the floor → clamps to 1; 999 is above the ceiling → 168.
        let zero = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            Some(0),
            None,
            None,
        ));
        assert!(zero.contains("ago(1h)"));
        let huge = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            Some(999),
            None,
            None,
        ));
        assert!(huge.contains("ago(168h)"));
    }

    #[test]
    fn kql_clamps_limit() {
        let huge = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            None,
            None,
            Some(99_999),
        ));
        assert!(huge.contains("take 1000"));
        let zero = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            None,
            None,
            Some(0),
        ));
        assert!(zero.contains("take 1"));
    }

    #[test]
    fn kql_sanitizes_hostile_service_filter() {
        // A KQL-injection attempt: smuggle a `"; drop ContainerAppConsoleLogs_CL`
        // through the service field. The filter strips everything but [A-Za-z0-9-_].
        let kql = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            None,
            Some(r#"ca-s10-query"; drop ContainerAppConsoleLogs_CL//"#),
            None,
        ));
        assert!(kql.contains(r#"ContainerName_s == "ca-s10-querydropContainerAppConsoleLogs_CL""#));
        assert!(!kql.contains("\";"));
        assert!(!kql.contains("//"));
    }

    #[test]
    fn empty_service_after_sanitization_yields_no_filter() {
        // All-special-char input sanitizes to empty → no where clause emitted.
        let kql = build_kql(&req(
            AdminLogQueryId::ContainerAppStdout,
            None,
            Some(";\"'/\\"),
            None,
        ));
        assert!(!kql.contains("ContainerName_s =="));
    }

    #[test]
    fn activity_log_ignores_service_filter() {
        // service is only meaningful for the ContainerApp queries.
        let kql = build_kql(&req(
            AdminLogQueryId::ActivityLogErrors,
            None,
            Some("ca-s10-query"),
            None,
        ));
        assert!(!kql.contains("ContainerName_s"));
        assert!(kql.contains("AzureActivity"));
        assert!(kql.contains("ActivityStatusValue"));
    }

    #[test]
    fn errors_query_filters_by_regex() {
        let kql = build_kql(&req(AdminLogQueryId::ContainerAppErrors, None, None, None));
        assert!(kql.contains("matches regex"));
        assert!(kql.contains("(?i)(error|panic|exception|traceback|fatal|"));
        assert!(kql.contains("missing in the resolved migrations"));
    }

    #[test]
    fn column_projection_matches_scrub_indices() {
        // Sanity: every scrub column index must be in-bounds for the column list.
        for q in [
            AdminLogQueryId::ContainerAppStdout,
            AdminLogQueryId::ContainerAppErrors,
            AdminLogQueryId::ActivityLogErrors,
            AdminLogQueryId::AppTraces,
        ] {
            let cols = columns_for(q);
            for &idx in scrub_columns_for(q) {
                assert!(
                    idx < cols.len(),
                    "scrub index {idx} out of range for {:?} (cols={})",
                    q,
                    cols.len()
                );
            }
        }
    }
}
