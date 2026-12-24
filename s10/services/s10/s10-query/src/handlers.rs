//! s10-query handlers — tenant-scoped reads against Postgres `raw_envelopes`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use s10_core::auth::{
    apply_act_as, authenticate, authenticate_admin, authenticate_tenant_key, ActAsError, Principal,
    Role,
};
use s10_core::rbac;
use s10_core::store::{
    BreakdownMeasure, EnvelopeQuery, EnvelopeRow, GroupBy, LlmCostDim, MetricsGroup, MetricsQuery,
    MetricsValue, RetentionQuery, SortOrder, StickinessQuery, TimeBucket, MAX_QUERY_LIMIT,
    TENANT_COUNT_WINDOW_MS,
};

use crate::AppState;

fn require_tenant<'a>(
    headers: &'a HeaderMap,
    keys: &'a std::collections::HashMap<String, String>,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    match authenticate_tenant_key(headers, keys) {
        Some(t) => Ok(t),
        None => Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )),
    }
}

pub async fn health(State(state): State<AppState>) -> Json<Value> {
    let db = match state.store.ping().await {
        Ok(()) => "ok",
        Err(_) => "unreachable",
    };
    Json(json!({ "status": "ok", "db": db }))
}

// ── /v1/timeseries ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct TimeseriesParams {
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Optional filter on event name.
    #[serde(default)]
    pub event: Option<String>,
    /// minute | hour (default) | day
    #[serde(default)]
    pub granularity: Option<String>,
}

/// How a `/v1/timeseries` granularity maps to buckets and window limits.
#[derive(Debug, PartialEq, Eq)]
pub struct TimeseriesPlan {
    pub bucket: TimeBucket,
    /// Window used when the caller doesn't pass `from_ms`.
    pub default_window_ms: i64,
    /// Largest window we'll scan, so one request can't sweep months of minutes.
    pub max_window_ms: i64,
}

impl TimeseriesPlan {
    pub fn for_granularity(granularity: &str) -> Option<Self> {
        const HOUR: i64 = 3_600_000;
        const DAY: i64 = 24 * HOUR;
        let (bucket, default_window_ms, max_window_ms) = match granularity {
            "minute" => (TimeBucket::Minute, HOUR, DAY),
            "hour" => (TimeBucket::Hour, DAY, 7 * DAY),
            "day" => (TimeBucket::Day, 30 * DAY, 90 * DAY),
            _ => return None,
        };
        Some(Self {
            bucket,
            default_window_ms,
            max_window_ms,
        })
    }
}

pub async fn timeseries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TimeseriesParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let tenant = require_tenant(&headers, &state.config.query_keys)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);

    let granularity = q.granularity.as_deref().unwrap_or("hour");
    let Some(plan) = TimeseriesPlan::for_granularity(granularity) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "bad_granularity",
                "detail": "granularity must be minute, hour or day",
            })),
        ));
    };
    let max_window_ms = plan.max_window_ms;
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(plan.default_window_ms));

    let window = to_ms.saturating_sub(from_ms);
    if window > max_window_ms {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "window_too_large",
                "detail": format!(
                    "granularity={granularity} allows a maximum window of {}ms",
                    max_window_ms
                )
            })),
        ));
    }

    let rows = state
        .store
        .timeseries(tenant, from_ms, to_ms, q.event.as_deref(), plan.bucket)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "timeseries query failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "db", "detail": e.to_string() })),
            )
        })?;

    let points: Vec<Value> = rows
        .into_iter()
        .map(|(t, c)| json!({ "t": t, "count": c }))
        .collect();

    Ok(Json(json!({
        "shape": "timeseries",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": false,
            "notes": [],
        },
        "data": {
            "interval": granularity,
            "points": points,
        },
    })))
}

#[derive(Deserialize)]
pub struct SiteParams {
    tenant_id: Option<String>,
    from_ms: i64,
    to_ms: i64,
    goal: String,
}

pub async fn site_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SiteParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let duration = q.to_ms.saturating_sub(q.from_ms);
    if !(1..=30 * 86_400_000).contains(&duration)
        || q.from_ms < 0
        || q.to_ms > 253402300799999
        || q.goal.len() > 256
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_report_range_or_goal"})),
        ));
    }
    let step = match duration {
        ..=3_600_000 => 60,
        3_600_001..=86_400_000 => 3600,
        _ => 86400,
    };
    let data = state
        .store
        .site_report(&tenant, q.from_ms, q.to_ms, &q.goal, step)
        .await
        .map_err(|e| {
            tracing::error!(error=?e,"site report failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"site_report_failed"})),
            )
        })?;
    Ok(Json(json!({"data":data})))
}

// ── /v1/breakdown ──────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct BreakdownParams {
    /// event | bug | page | metric (default: event)
    #[serde(default)]
    pub kind: Option<String>,
    /// name | source | kind | received_via | attributes.FIELD (default: name)
    #[serde(default)]
    pub dim: Option<String>,
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// events (default) | uniques. `uniques` is an exact count of distinct
    /// identities per key (Postgres `count(distinct …)`).
    #[serde(default)]
    pub measure: Option<String>,
    /// Max rows returned (default 25, max 100)
    #[serde(default)]
    pub limit: Option<u32>,
}

pub async fn breakdown(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<BreakdownParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let tenant = tenant.as_str();

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(7 * 86_400_000));
    let kind = q.kind.as_deref().unwrap_or("event");
    let dim = q.dim.as_deref().unwrap_or("name");
    let measure = match q.measure.as_deref() {
        None | Some("events") => BreakdownMeasure::Events,
        Some("uniques") => BreakdownMeasure::Uniques,
        Some(other) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_measure",
                    "detail": format!("measure must be one of events|uniques, got {other:?}"),
                })),
            ));
        }
    };
    let limit = q.limit.unwrap_or(25).clamp(1, 100) as i64;

    let rows = state
        .store
        .breakdown(tenant, kind, dim, measure, from_ms, to_ms, limit)
        .await
        .map_err(breakdown_error)?;

    let truncated = rows.len() as i64 == limit;
    let result: Vec<Value> = rows
        .into_iter()
        .map(|g| json!({ "key": g.key, "count": g.count }))
        .collect();

    Ok(Json(json!({
        "shape": "categorical",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": truncated,
            "notes": [],
        },
        "data": {
            "dimension": dim,
            "rows": result,
        },
    })))
}

/// Map a breakdown store error to a response. Allowlist rejections from
/// `breakdown_dim_to_sql` are caller errors (400), not DB faults.
fn breakdown_error(e: anyhow::Error) -> (StatusCode, Json<Value>) {
    let msg = e.to_string();
    if msg.contains("breakdown dimension") || msg.contains("breakdown attribute") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_dimension", "detail": msg })),
        );
    }
    // Timeouts and store faults share the admin mapping (504 or 502).
    db_error(e)
}

/// Resolve the single tenant a single-tenant read (breakdown, funnel) runs
/// against. The store has no cross-tenant path, so operators must pin
/// `tenant_id`; scoped roles are forced to their own tenant and may not request
/// another's.
fn pin_single_tenant(
    principal: &Principal,
    requested: Option<&str>,
) -> Result<String, (StatusCode, Json<Value>)> {
    match principal.role {
        Role::Operator => requested.map(str::to_string).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "tenant_required",
                    "detail": "operators must pin tenant_id for this query",
                })),
            )
        }),
        Role::TenantAdmin | Role::Viewer => {
            if let Some(req) = requested {
                if Some(req) != principal.tenant.as_deref() {
                    return Err(forbidden(
                        "tenant_scope",
                        "this key may only query its own tenant",
                    ));
                }
            }
            principal
                .tenant
                .clone()
                .ok_or_else(|| forbidden("tenant_scope", "scoped key has no tenant"))
        }
    }
}

// ── /v1/llm/cost ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct LlmCostParams {
    /// model (default) | provider | model_provider | operation | day
    #[serde(default)]
    pub group_by: Option<String>,
    /// Operator-only: pin the rollup to one tenant. Omit for all tenants.
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Max rows returned (default 25, max 100)
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Map the `group_by` query param to its enum. Only enum values reach the
/// SQL, so unknown strings never get to the store.
fn parse_llm_cost_dim(group_by: Option<&str>) -> Result<LlmCostDim, String> {
    match group_by {
        None | Some("model") => Ok(LlmCostDim::Model),
        Some("provider") => Ok(LlmCostDim::Provider),
        Some("model_provider") => Ok(LlmCostDim::ModelProvider),
        Some("operation") => Ok(LlmCostDim::Operation),
        Some("day") => Ok(LlmCostDim::Day),
        other => Err(format!(
            "group_by must be one of model|provider|model_provider|operation|day, got {other:?}"
        )),
    }
}

/// LLM cost rollup over `ai.usage` events and `ai.generation` spans.
/// It only returns aggregates, never a raw envelope, so prompt and completion
/// text never pass through here. Operators can roll up across all tenants or
/// pin one. Scoped roles are pinned to their own tenant.
pub async fn llm_cost(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LlmCostParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    // Resolve the effective tenant the same way scope_query does: operators may
    // span all tenants (None) or pin one; scoped roles are forced to their own.
    let tenant: Option<String> = match principal.role {
        Role::Operator => q.tenant_id.clone(),
        Role::TenantAdmin | Role::Viewer => {
            if let Some(req) = &q.tenant_id {
                if Some(req) != principal.tenant.as_ref() {
                    return Err(forbidden(
                        "tenant_scope",
                        "this key may only query its own tenant",
                    ));
                }
            }
            principal.tenant.clone()
        }
    };

    let dim = parse_llm_cost_dim(q.group_by.as_deref()).map_err(|detail| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_group_by", "detail": detail })),
        )
    })?;

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(7 * 86_400_000));
    // Day buckets need one row per day, so the default/cap is a year of rows
    // rather than the categorical top-N.
    let limit = match dim {
        LlmCostDim::Day => q.limit.unwrap_or(92).clamp(1, 366) as i64,
        _ => q.limit.unwrap_or(25).clamp(1, 100) as i64,
    };

    let rows = state
        .store
        .llm_cost(tenant.as_deref(), dim, from_ms, to_ms, limit)
        .await
        .map_err(db_error)?;

    let truncated = rows.len() as i64 == limit;
    let mut tot_calls = 0i64;
    let mut tot_tokens = 0i64;
    let mut tot_cost = 0f64;
    let result: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            tot_calls += r.calls;
            tot_tokens += r.total_tokens;
            tot_cost += r.cost_usd;
            json!({
                "key": r.key,
                "calls": r.calls,
                "input_tokens": r.input_tokens,
                "output_tokens": r.output_tokens,
                "total_tokens": r.total_tokens,
                "cost_usd": r.cost_usd,
            })
        })
        .collect();

    let dimension = match dim {
        LlmCostDim::Model => "model",
        LlmCostDim::Provider => "provider",
        LlmCostDim::ModelProvider => "model_provider",
        LlmCostDim::Operation => "operation",
        LlmCostDim::Day => "day",
    };

    Ok(Json(json!({
        "shape": "llm_cost",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": truncated,
            "notes": [],
        },
        "data": {
            "dimension": dimension,
            "rows": result,
            "totals": { "calls": tot_calls, "total_tokens": tot_tokens, "cost_usd": tot_cost },
        },
    })))
}

#[derive(Debug, Deserialize)]
pub struct LlmOperationsParams {
    service: Option<String>,
    operation: Option<String>,
    tenant: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    group_by: Option<s10_core::llm_operations::OperationDimension>,
}

#[derive(Deserialize)]
pub struct EvalParams {
    tenant: Option<String>,
    from_ms: i64,
    to_ms: i64,
    suite: Option<String>,
    release: Option<String>,
    operation: Option<String>,
}

pub async fn eval_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<EvalParams>,
) -> Result<Json<s10_core::store::EvalSummary>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = generations_tenant(&principal, q.tenant.as_deref())?;
    if q.from_ms < 0 || q.to_ms <= q.from_ms || q.to_ms - q.from_ms > 366 * 86_400_000 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_window"})),
        ));
    }
    let window = s10_core::store::EvalWindow {
        tenant,
        from_ms: q.from_ms,
        to_ms: q.to_ms,
        suite: q.suite,
        release: q.release,
        operation: q.operation,
    };
    state
        .store
        .eval_summary(&window)
        .await
        .map(Json)
        .map_err(db_error)
}

pub async fn llm_operations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<LlmOperationsParams>,
) -> Result<Json<s10_core::llm_operations::OperationReport>, (StatusCode, Json<Value>)> {
    use s10_core::llm_operations::{scoped_report, OperationDimension};

    let principal = resolve(&headers, &state.config)?;
    let tenant_id = generations_tenant(&principal, params.tenant.as_deref())?;
    let to_ms = params
        .to_ms
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let from_ms = params
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(7 * 86_400_000));
    const MAX_WINDOW_MS: i64 = 30 * 86_400_000;
    if from_ms < 0
        || to_ms <= from_ms
        || to_ms.saturating_sub(from_ms) > MAX_WINDOW_MS
        || DateTime::from_timestamp_millis(to_ms).is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_window",
                "detail": "Use a nonnegative, increasing epoch-millisecond range of at most 30 days"
            })),
        ));
    }
    let query = EnvelopeQuery {
        tenant_id,
        from_ms: Some(from_ms),
        to_ms: Some(to_ms),
        kind: Some("span".to_owned()),
        ..Default::default()
    };
    let attempts = state
        .store
        .operation_signals(&query)
        .await
        .map_err(db_error)?;
    Ok(Json(scoped_report(
        attempts,
        params.group_by.unwrap_or(OperationDimension::Service),
        params.service.as_deref(),
        params.operation.as_deref(),
    )))
}

// ── /v1/llm/generations ──────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct LlmGenerationsParams {
    /// Operator-only narrowing to a single tenant; scoped keys are pinned to
    /// their own tenant and rejected if they name another.
    #[serde(default)]
    pub tenant: Option<String>,
    /// Filter on `attributes."ai.model"` (exact match).
    #[serde(default)]
    pub model: Option<String>,
    /// Filter on `attributes."ai.operation"` (exact match).
    #[serde(default)]
    pub operation: Option<String>,
    pub service: Option<String>,
    pub release: Option<String>,
    pub issue: Option<String>,
    /// Filter on `trace_context.trace_id`.
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Max rows (default 50, clamped to MAX_QUERY_LIMIT).
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    /// `newest` (default) | `oldest`
    #[serde(default)]
    pub order: Option<String>,
}

/// Turn an `ai.generation` span into the record the console shows.
/// `include_text` controls whether prompt and completion are included; viewers
/// only ever get metadata. Numeric fields fall back to `body` (the shape older
/// emitters used). If `cost_usd` wasn't recorded we estimate it from the
/// pricing table, so rows match the /v1/llm/cost rollup.
fn to_generation_record(
    signal_id: &str,
    tenant_id: &str,
    ingested_at_ms: i64,
    env: &Value,
    include_text: bool,
) -> Value {
    let occurred_at_ms = env
        .get("occurred_at")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(ingested_at_ms);

    let text_attr = |k: &str| {
        env.pointer(&format!("/attributes/{k}"))
            .and_then(Value::as_str)
            .or_else(|| env.pointer(&format!("/body/{k}")).and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    };
    let num = |k: &str| {
        env.pointer(&format!("/measurements/{k}"))
            .and_then(Value::as_f64)
            .or_else(|| env.pointer(&format!("/body/{k}")).and_then(Value::as_f64))
    };

    let provider = text_attr("ai.provider");
    let model = text_attr("ai.model");
    let operation = text_attr("ai.operation");
    let input_tokens = num("input_tokens").unwrap_or(0.0) as i64;
    let output_tokens = num("output_tokens").unwrap_or(0.0) as i64;
    let total_tokens = num("total_tokens")
        .map(|v| v as i64)
        .unwrap_or(input_tokens + output_tokens);
    let (cost_usd, cost_estimated) = match num("cost_usd") {
        Some(c) => (c, false),
        None => (
            s10_core::pricing::estimate_cost_usd(&provider, &model, input_tokens, output_tokens)
                .unwrap_or(0.0),
            true,
        ),
    };

    let start = env.pointer("/span/start_time").and_then(Value::as_i64);
    let end = env.pointer("/span/end_time").and_then(Value::as_i64);
    let duration_ms = match (start, end) {
        (Some(s), Some(e)) if e >= s => Some(e - s),
        _ => None,
    };

    let cost = s10_core::llm_operations::attempt_cost(env);
    let mut rec = json!({
        "signal_id": signal_id,
        "tenant_id": tenant_id,
        "occurred_at_ms": occurred_at_ms,
        "ingested_at_ms": ingested_at_ms,
        "provider": provider,
        "model": model,
        "operation": operation,
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        "total_tokens": total_tokens,
        "cost_usd": cost_usd,
        "cost_estimated": cost_estimated,
        "cost_source": cost.source,
        "missing_usage": cost.missing_usage,
        "attempt": s10_core::llm_operations::attempt_number(env),
        "outcome": text_attr("ai.outcome"),
        "first_output_ms": num("first_output_ms"),
        "duration_ms": duration_ms,
        "release": env.pointer("/resource/service_version").and_then(Value::as_str),
        "service": env.pointer("/resource/service_name").and_then(Value::as_str),
        "status": env.pointer("/span/status").cloned().unwrap_or(Value::Null),
        "trace_id": env.pointer("/trace_context/trace_id").cloned().unwrap_or(Value::Null),
        "span_id": env.pointer("/trace_context/span_id").cloned().unwrap_or(Value::Null),
        "parent_span_id": env.pointer("/trace_context/parent_span_id").cloned().unwrap_or(Value::Null),
        "operation_id": ai_attribute(env, "ai.operation_id"),
        "text_redacted": !include_text,
    });
    if env.pointer("/attributes/ai.failure.reason").is_some() {
        // Project a fixed vocabulary even for direct-wire producers. Provider
        // exception strings can contain prompt text or credentials.
        let allowed = |key: &str, choices: &[&str]| {
            let value = env
                .pointer(&format!("/attributes/ai.failure.{key}"))
                .and_then(Value::as_str);
            value
                .filter(|v| choices.contains(v))
                .unwrap_or("unknown")
                .to_owned()
        };
        rec["failure"] = json!({
            "reason": allowed("reason", &["usage_limit", "context_overflow", "invalid_tool_schema", "unsupported_option", "stream_disconnect", "rate_limited", "access_denied"]),
            "stage": allowed("stage", &["queue", "request", "stream", "tool"]),
            "disposition": allowed("disposition", &["park", "fail", "retry"]),
            "provider_type": allowed("provider_type", &["invalid_request_error", "billing_error", "insufficient_quota", "context_length_exceeded", "rate_limit_error", "authentication_error", "permission_error", "overloaded_error", "api_error"]),
            "http_status": env.pointer("/attributes/ai.failure.http_status").and_then(Value::as_u64).filter(|s| (100..=599).contains(s)),
            "release": env.pointer("/resource/service_version").and_then(Value::as_str),
        });
    }
    if include_text {
        rec["prompt"] = env.pointer("/body/prompt").cloned().unwrap_or(Value::Null);
        rec["completion"] = env
            .pointer("/body/completion")
            .cloned()
            .unwrap_or(Value::Null);
    }
    rec
}

/// Resolve the effective tenant for a generations read: scoped principals are
/// pinned to their own tenant (and rejected if they name another); operators
/// may narrow to one tenant or span all by omitting it.
fn generations_tenant(
    principal: &Principal,
    requested: Option<&str>,
) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    match &principal.tenant {
        Some(scoped) => {
            if let Some(req) = requested {
                if req != scoped {
                    return Err(forbidden(
                        "tenant_scope",
                        "this key may only read its own tenant's generations",
                    ));
                }
            }
            Ok(Some(scoped.clone()))
        }
        None => Ok(requested.map(str::to_string)),
    }
}

/// List `ai.generation` spans (the Langfuse-style generations log). Metadata
/// for every role; scrubbed prompt/completion text only for operator and
/// tenant_admin — viewers get `text_redacted: true` rows.
pub async fn llm_generations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<LlmGenerationsParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant_id = generations_tenant(&principal, params.tenant.as_deref())?;
    let include_text = !matches!(principal.role, Role::Viewer);

    let mut attribute_filters: Vec<(String, String)> = Vec::new();
    if let Some(m) = &params.model {
        attribute_filters.push(("attributes.ai.model".to_string(), m.clone()));
    }
    if let Some(o) = &params.operation {
        attribute_filters.push(("attributes.ai.operation".to_string(), o.clone()));
    }
    if let Some(t) = &params.trace_id {
        attribute_filters.push(("trace_context.trace_id".to_string(), t.clone()));
    }

    for (path, value) in [
        ("resource.service_name", params.service),
        ("resource.service_version", params.release),
        ("ai_issue_fingerprint", params.issue),
    ] {
        if let Some(value) = value {
            attribute_filters.push((path.to_string(), value));
        }
    }

    let order = match params.order.as_deref() {
        Some("oldest") => SortOrder::Oldest,
        _ => SortOrder::Newest,
    };
    let q = EnvelopeQuery {
        tenant_id: tenant_id.clone(),
        tenant_exclusions: Vec::new(),
        report_only: false,
        kind: Some("span".to_string()),
        name: Some("ai.generation".to_string()),
        from_ms: params.from_ms,
        to_ms: params.to_ms,
        attribute_filters,
        limit: params.limit.unwrap_or(50).clamp(1, MAX_QUERY_LIMIT),
        offset: params.offset.unwrap_or(0).max(0),
        order,
    };

    let rows = state.store.query_envelopes(&q).await.map_err(db_error)?;
    let generations: Vec<Value> = rows
        .iter()
        .map(|row| {
            let env: Value = serde_json::from_str(&row.envelope).unwrap_or(Value::Null);
            to_generation_record(
                &row.signal_id,
                &row.tenant_id,
                row.ingested_at_ms,
                &env,
                include_text,
            )
        })
        .collect();

    Ok(Json(json!({
        "role": principal.role.as_str(),
        "tenant": tenant_id,
        "count": generations.len(),
        "generations": generations,
    })))
}

#[derive(Debug, Deserialize)]
pub struct LlmGenerationDetailParams {
    #[serde(default)]
    pub tenant: Option<String>,
}

/// Fetch one `ai.generation` span by signal id. Roles see the same fields as in
/// the list. Any other kind or name returns 404, so this can't be used to read
/// arbitrary raw envelopes.
pub async fn llm_generation_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signal_id): Path<String>,
    Query(params): Query<LlmGenerationDetailParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant_id = generations_tenant(&principal, params.tenant.as_deref())?;
    let include_text = !matches!(principal.role, Role::Viewer);

    let env = state
        .store
        .get_envelope(tenant_id.as_deref(), &signal_id)
        .await
        .map_err(db_error)?
        .ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))))?;

    let is_generation = env.get("kind").and_then(Value::as_str) == Some("span")
        && env.get("name").and_then(Value::as_str) == Some("ai.generation");
    if !is_generation {
        return Err((StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))));
    }

    let env_tenant = tenant_id
        .or_else(|| {
            env.get("tenant_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let operation = match ai_attribute(&env, "ai.operation_id") {
        Some(id) if !env_tenant.is_empty() => ai_operation(&state, &env_tenant, id).await?,
        _ => None,
    };
    Ok(Json(json!({
        "role": principal.role.as_str(),
        "generation": to_generation_record(&signal_id, &env_tenant, 0, &env, include_text),
        "operation_trace": operation,
    })))
}

// ── /v1/llm/operations ───────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct LlmOperationParams {
    tenant: Option<String>,
    operation_id: Option<String>,
    provider_request_id: Option<String>,
}

type QueryError = (StatusCode, Json<Value>);

fn ai_attribute<'a>(env: &'a Value, key: &str) -> Option<&'a str> {
    env.get("attributes")?
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
}

fn ai_measurement(env: &Value, key: &str) -> Option<f64> {
    env.get("measurements")?
        .get(key)?
        .as_f64()
        .filter(|v| *v >= 0.0)
}

fn operation_query(tenant: &str, key: &str, value: &str) -> EnvelopeQuery {
    EnvelopeQuery {
        tenant_id: Some(tenant.to_string()),
        kind: Some("span".to_string()),
        attribute_filters: vec![(key.to_string(), value.to_string())],
        order: SortOrder::Oldest,
        limit: MAX_QUERY_LIMIT,
        ..Default::default()
    }
}

/// Opaque IDs are exact tenant-scoped lookup keys. Multiple attempts with the
/// same provider request ID are ambiguous and require further investigation.
pub async fn llm_operation_lookup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<LlmOperationParams>,
) -> Result<Json<Value>, QueryError> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = generations_tenant(&principal, params.tenant.as_deref())?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "tenant_required" })),
            )
        })?;
    let (operation, signal_id) = match (params.operation_id, params.provider_request_id) {
        (Some(id), None) if !id.is_empty() => (ai_operation(&state, &tenant, &id).await?, None),
        (None, Some(id)) if !id.is_empty() => {
            let query = EnvelopeQuery {
                name: Some("ai.generation".to_string()),
                limit: 2,
                ..operation_query(&tenant, "attributes.ai.provider_request_id", &id)
            };
            let rows = state
                .store
                .query_envelopes(&query)
                .await
                .map_err(db_error)?;
            match rows.as_slice() {
                [] => (None, None),
                [row] => {
                    let env: Value =
                        serde_json::from_str(&row.envelope).map_err(|err| db_error(err.into()))?;
                    let operation = match ai_attribute(&env, "ai.operation_id") {
                        Some(id) => ai_operation(&state, &tenant, id).await?,
                        None => None,
                    };
                    (operation, Some(row.signal_id.as_str().to_owned()))
                }
                _ => {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(json!({ "error": "ambiguous_request_id" })),
                    ))
                }
            }
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "one_lookup_id_required" })),
            ))
        }
    };
    if operation.is_none() && signal_id.is_none() {
        return Err((StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))));
    }
    Ok(Json(
        json!({ "operation_trace": operation, "matched_signal_id": signal_id }),
    ))
}

async fn ai_operation(
    state: &AppState,
    tenant: &str,
    id: &str,
) -> Result<Option<Value>, QueryError> {
    let rows = state
        .store
        .query_envelopes(&operation_query(tenant, "attributes.ai.operation_id", id))
        .await
        .map_err(db_error)?;
    let truncated = rows.len() as i64 == MAX_QUERY_LIMIT;
    let mut steps: Vec<Value> = rows.iter().filter_map(ai_operation_step).collect();
    if steps.is_empty() {
        return Ok(None);
    }
    steps.sort_by(|a, b| {
        let key = |step: &Value| step["started_at_ms"].as_i64().unwrap_or(i64::MAX);
        key(a)
            .cmp(&key(b))
            .then_with(|| a["signal_id"].as_str().cmp(&b["signal_id"].as_str()))
    });
    let outcome = steps
        .iter()
        .rev()
        .filter(|step| step["name"] == "ai.operation")
        .find_map(|step| step["outcome"].as_str())
        .or_else(|| {
            if truncated {
                return None;
            }
            steps
                .iter()
                .filter(|step| step["name"] == "ai.generation")
                .max_by_key(|step| (step["attempt"].as_u64(), step["started_at_ms"].as_i64()))
                .and_then(|step| step["outcome"].as_str())
        })
        .filter(|outcome| matches!(*outcome, "success" | "failure"));
    Ok(Some(json!({
        "operation_id": id,
        "outcome": outcome,
        "truncated": truncated,
        "steps": steps,
    })))
}

fn ai_operation_step(row: &EnvelopeRow) -> Option<Value> {
    let env: Value = serde_json::from_str(&row.envelope).ok()?;
    let name = env.get("name")?.as_str()?;
    if !matches!(
        name,
        "ai.operation" | "ai.queue" | "ai.generation" | "ai.tool"
    ) {
        return None;
    }
    let start = env.pointer("/span/start_time").and_then(Value::as_i64);
    let end = env.pointer("/span/end_time").and_then(Value::as_i64);
    let duration = end
        .zip(start)
        .and_then(|(end, start)| end.checked_sub(start))
        .filter(|d| *d >= 0);
    let attempt = env.pointer("/attributes/ai.attempt");
    let attempt = attempt.and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
    Some(json!({
        "service": env.pointer("/resource/service_name").and_then(Value::as_str),
        "release": env.pointer("/resource/service_version").and_then(Value::as_str),
        "operation": ai_attribute(&env, "ai.operation"),
        "name": name,
        "signal_id": row.signal_id,
        "trace_id": env.pointer("/trace_context/trace_id").and_then(Value::as_str),
        "span_id": env.pointer("/trace_context/span_id").and_then(Value::as_str),
        "parent_span_id": env.pointer("/trace_context/parent_span_id").and_then(Value::as_str),
        "started_at_ms": start,
        "duration_ms": duration,
        "attempt": attempt,
        "provider_request_id": ai_attribute(&env, "ai.provider_request_id"),
        "outcome": ai_attribute(&env, "ai.outcome"),
        "status": env.pointer("/span/status").and_then(Value::as_str),
        "failure_reason": ai_attribute(&env, "ai.failure.reason"),
        "http_status": env.pointer("/attributes/ai.failure.http_status")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .filter(|code| (100..=599).contains(code)),
        "queue_wait_ms": ai_measurement(&env, "queue_wait_ms"),
        "provider_latency_ms": ai_measurement(&env, "provider_latency_ms"),
        "first_output_ms": ai_measurement(&env, "first_output_ms"),
        "tool_ms": ai_measurement(&env, "tool_ms"),
    }))
}

// ── /v1/trace/:trace_id ──────────────────────────────────────────────────────

/// Trace tree: every signal that shares a `trace_id`. We only return span
/// fields plus a small allowlist of attributes, so the raw envelope (and any
/// free-form text in it) never leaves this handler. Access goes through
/// `scope_query`: operators see the trace across tenants, scoped roles are
/// pinned to their tenant, and viewers get a 403 because they can't filter on
/// attributes.
pub async fn trace_tree(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(trace_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    if trace_id.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "bad_request", "detail": "trace_id is required" })),
        ));
    }

    let mut q = EnvelopeQuery {
        attribute_filters: vec![("trace_context.trace_id".to_string(), trace_id.clone())],
        order: SortOrder::Oldest,
        limit: MAX_QUERY_LIMIT,
        ..Default::default()
    };
    scope_query(&principal, &mut q)?;
    let rows = state.store.query_envelopes(&q).await.map_err(db_error)?;
    let count = rows.len();
    let truncated = count as i64 == MAX_QUERY_LIMIT;

    let mut nodes: Vec<Value> = rows.iter().map(trace_node).collect();
    nodes.sort_by_key(node_start_key);

    Ok(Json(json!({
        "shape": "trace_tree",
        "meta": { "role": principal.role.as_str(), "trace_id": trace_id, "count": count, "truncated": truncated },
        "data": { "nodes": nodes },
    })))
}

/// Project one envelope row into a trace-tree node. Lifts span fields and a
/// small attribute allowlist; never emits the raw envelope or unknown
/// attribute keys (which could carry free-form text).
fn trace_node(row: &EnvelopeRow) -> Value {
    let env: Value = serde_json::from_str(&row.envelope).unwrap_or(Value::Null);
    let p = |path: &str| env.pointer(path).cloned().unwrap_or(Value::Null);
    // Attribute allowlist — only structural/identifying keys, no prompt text.
    const ATTR_ALLOW: &[&str] = &[
        "ai.model",
        "ai.provider",
        "http.method",
        "http.route",
        "http.status_code",
        "db.system",
        "db.operation",
    ];
    let mut attrs = serde_json::Map::new();
    if let Some(obj) = env.pointer("/attributes").and_then(Value::as_object) {
        for k in ATTR_ALLOW {
            if let Some(v) = obj.get(*k) {
                attrs.insert((*k).to_string(), v.clone());
            }
        }
    }
    json!({
        "signal_id": row.signal_id,
        "tenant_id": row.tenant_id,
        "kind": row.kind,
        "name": p("/name"),
        "span_id": p("/trace_context/span_id"),
        "parent_span_id": p("/trace_context/parent_span_id"),
        "start_time": p("/span/start_time"),
        "end_time": p("/span/end_time"),
        "status": p("/span/status"),
        "span_kind": p("/span/kind"),
        "service": p("/resource/service_name"),
        "ingested_at_ms": row.ingested_at_ms,
        "attributes": Value::Object(attrs),
    })
}

/// Sort key for trace nodes: span start_time when present, else ingested_at.
/// Pulled out so it can be unit-tested without a DB.
fn node_start_key(node: &Value) -> i64 {
    node.get("start_time")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            node.get("ingested_at_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        })
}

// ── /v1/metrics/aggregate ────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MetricsAggregateParams {
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Envelope kind to scan (default `span`).
    #[serde(default)]
    pub kind: Option<String>,
    /// Envelope name to scan (required), e.g. `http.server.request`.
    pub name: String,
    /// `span_duration_ms` (default) | `measurements.<key>`
    #[serde(default)]
    pub value: Option<String>,
    /// `attributes.<key>` | `bucket:minute|hour|day` (default `bucket:hour`)
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Max groups returned (default 50, clamped to MAX_QUERY_LIMIT).
    #[serde(default)]
    pub limit: Option<i64>,
}

/// Parse the `value` param. Keys are re-validated by the store; this only
/// decides the enum shape.
fn parse_metrics_value(raw: Option<&str>) -> Result<MetricsValue, String> {
    match raw {
        None | Some("span_duration_ms") => Ok(MetricsValue::SpanDurationMs),
        Some(other) => match other.strip_prefix("measurements.") {
            Some(key) if !key.is_empty() => Ok(MetricsValue::Measurement(key.to_string())),
            _ => Err(format!(
                "value must be span_duration_ms or measurements.<key>, got {other:?}"
            )),
        },
    }
}

/// Context keys that may be grouped on. It's a fixed list so identifying
/// fields (`ip`, `user_agent`, geo finer than country) can never become group
/// keys. `pathname`/`route` are there for web-vitals-by-page.
const CONTEXT_GROUP_KEYS: &[&str] = &[
    "pathname",
    "route",
    "referrer",
    "device_type",
    "country",
    "browser",
    "os",
];

/// Parse the `group_by` param. The store checks keys again.
fn parse_metrics_group(raw: Option<&str>) -> Result<MetricsGroup, String> {
    match raw {
        None | Some("bucket:hour") => Ok(MetricsGroup::Bucket(TimeBucket::Hour)),
        Some("bucket:minute") => Ok(MetricsGroup::Bucket(TimeBucket::Minute)),
        Some("bucket:day") => Ok(MetricsGroup::Bucket(TimeBucket::Day)),
        Some(other) => {
            if let Some(key) = other.strip_prefix("attributes.") {
                if !key.is_empty() {
                    return Ok(MetricsGroup::Attribute(key.to_string()));
                }
            }
            if let Some(key) = other.strip_prefix("context.") {
                if CONTEXT_GROUP_KEYS.contains(&key) {
                    return Ok(MetricsGroup::Context(key.to_string()));
                }
                return Err(format!(
                    "context group key must be one of {CONTEXT_GROUP_KEYS:?}, got {key:?}"
                ));
            }
            Err(format!(
                "group_by must be attributes.<key>, context.<key>, or bucket:minute|hour|day, got {other:?}"
            ))
        }
    }
}

/// Number crunching over one tenant's envelopes: count, error count, avg, sum
/// and p50/p95/p99 of a span duration or a measurement, grouped by attribute
/// or time bucket. It only returns aggregates, so every role may read it.
/// Tenant rules match funnel: operators pin `tenant_id`, scoped roles get
/// their own tenant.
pub async fn metrics_aggregate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<MetricsAggregateParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;

    let bad_request = |error: &str, detail: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": error, "detail": detail })),
        )
    };
    let value =
        parse_metrics_value(q.value.as_deref()).map_err(|d| bad_request("invalid_value", d))?;
    let group = parse_metrics_group(q.group_by.as_deref())
        .map_err(|d| bad_request("invalid_group_by", d))?;
    if q.name.trim().is_empty() {
        return Err(bad_request("invalid_name", "name is required".to_string()));
    }

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(86_400_000));
    let limit = q.limit.unwrap_or(50).clamp(1, MAX_QUERY_LIMIT);

    let rows = state
        .store
        .metrics_aggregate(&MetricsQuery {
            tenant: tenant.as_str(),
            kind: q.kind.as_deref().unwrap_or("span"),
            name: q.name.as_str(),
            value,
            group,
            from_ms,
            to_ms,
            limit,
        })
        .await
        .map_err(|e| {
            // Key-validation failures surface as 400s, not gateway errors.
            let msg = e.to_string();
            if msg.contains("invalid measurement key") || msg.contains("invalid attribute key") {
                bad_request("invalid_key", msg)
            } else {
                db_error(e)
            }
        })?;

    let truncated = rows.len() as i64 == limit;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "key": r.key,
                "count": r.count,
                "error_count": r.error_count,
                "avg": r.avg,
                "sum": r.sum,
                "p50": r.p50,
                "p95": r.p95,
                "p99": r.p99,
            })
        })
        .collect();

    Ok(Json(json!({
        "shape": "metrics",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": truncated,
            "notes": [],
        },
        "data": { "rows": data },
    })))
}

// ── /v1/dimensions ───────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct DimensionsParams {
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// The breakdown dimensions the console may offer. Keep this in sync with the
/// store's `breakdown_dim_to_sql` allowlist. `attributes.<key>` is a template
/// that the console fills in for each attribute it discovers.
const BREAKDOWN_DIMS: [&str; 7] = [
    "page_path",
    "name",
    "category",
    "kind",
    "source",
    "received_via",
    "attributes.<key>",
];

/// Feeds the console's Ask-panel autocomplete. Returns the distinct event
/// names, kinds and categories seen for the tenant, plus the fixed list of
/// breakdown dimensions. It never returns per-identity values. Tenant rules
/// match funnel and breakdown: operators pin a tenant, scoped roles get their
/// own.
pub async fn dimensions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DimensionsParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let tenant = tenant.as_str();

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(30 * 86_400_000));

    let dims = state
        .store
        .dimensions(tenant, from_ms, to_ms)
        .await
        .map_err(db_error)?;

    Ok(Json(json!({
        "shape": "dimensions",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": false,
            "notes": [],
        },
        "data": {
            "event_names": dims.event_names,
            "kinds": dims.kinds,
            "categories": dims.categories,
            "breakdown_dims": BREAKDOWN_DIMS,
        },
    })))
}

// ── /v1/funnel ─────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct FunnelParams {
    /// Ordered event names or exact page paths, e.g. "page:/pricing,signup".
    pub steps: String,
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Conversion window in hours (default 24, max 720)
    #[serde(default)]
    pub window_hours: Option<u32>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// Parse a comma-separated step list, enforcing the 2–8 step bound. Returns
/// `None` if the list is out of bounds so the handler can map it to a 400.
fn parse_funnel_steps(raw: &str) -> Option<Vec<String>> {
    let steps: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (2..=8).contains(&steps.len()).then_some(steps)
}

pub async fn funnel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<FunnelParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let tenant = tenant.as_str();

    let steps = parse_funnel_steps(&q.steps).ok_or((
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "invalid_steps",
            "detail": "funnel requires between 2 and 8 non-empty step names"
        })),
    ))?;

    let window_hours = q.window_hours.unwrap_or(24).clamp(1, 720) as i64;
    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let max_window_ms = 90 * 86_400_000;
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(max_window_ms));
    if to_ms.saturating_sub(from_ms) > max_window_ms {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "window_too_large",
                "detail": "funnel query window may not exceed 90 days"
            })),
        ));
    }

    let counts = state
        .store
        .funnel(tenant, &steps, window_hours, from_ms, to_ms)
        .await
        .map_err(|e| store_error("funnel", e))?;

    let start = counts.first().copied().unwrap_or(0);
    let step_rows: Vec<Value> = steps
        .iter()
        .zip(counts.iter())
        .enumerate()
        .map(|(i, (name, &count))| {
            let prev = if i == 0 { count } else { counts[i - 1] };
            let pct_of_prev = if prev > 0 {
                count as f64 / prev as f64
            } else {
                0.0
            };
            let pct_of_start = if start > 0 {
                count as f64 / start as f64
            } else {
                0.0
            };
            json!({
                "name": name,
                "count": count,
                "pct_of_prev": pct_of_prev,
                "pct_of_start": pct_of_start,
            })
        })
        .collect();

    Ok(Json(json!({
        "shape": "funnel",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": false,
            "notes": ["Steps use event names or page:/path. An anonymous ID is used if the distinct ID is missing. Records without either ID are excluded."],
        },
        "data": {
            "window_hours": window_hours,
            "eligible": start > 0,
            "steps": step_rows,
        },
    })))
}

// ── /v1/retention ──────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct RetentionParams {
    /// Event that defines cohort entry (e.g. "signup")
    pub cohort_event: String,
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Return event name, or "any" for any event (default: "any")
    #[serde(default)]
    pub return_event: Option<String>,
    /// day | week (default: week)
    #[serde(default)]
    pub granularity: Option<String>,
    /// Number of periods to show (default 8, max 52)
    #[serde(default)]
    pub periods: Option<u32>,
    /// Start of cohort window (epoch ms). Max 90 days lookback.
    #[serde(default)]
    pub from_ms: Option<i64>,
}

pub async fn retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<RetentionParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let tenant = tenant.as_str();

    let granularity = match q.granularity.as_deref().unwrap_or("week") {
        g @ ("day" | "week") => g,
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_granularity",
                    "detail": format!("granularity must be day|week, got {other:?}")
                })),
            ));
        }
    };
    let periods = q.periods.unwrap_or(8).clamp(1, 52) as i64;

    // Cohort window is capped to a 90-day lookback.
    let now_ms = Utc::now().timestamp_millis();
    let max_lookback_ms = 90 * 86_400_000;
    let earliest_from = now_ms.saturating_sub(max_lookback_ms);
    let from_ms = q.from_ms.unwrap_or(earliest_from).max(earliest_from);

    // The cohort-formation window ends at "now"; returns are counted by period
    // index beyond that, bounded by `periods` in the store.
    let to_ms = now_ms;

    let return_event = match q.return_event.as_deref() {
        None | Some("any") | Some("") => None,
        Some(name) => Some(name),
    };

    let cohorts = state
        .store
        .retention(&RetentionQuery {
            tenant,
            cohort_event: &q.cohort_event,
            return_event,
            granularity,
            periods,
            from_ms,
            to_ms,
        })
        .await
        .map_err(|e| store_error("retention", e))?;

    let period_labels: Vec<i64> = (0..periods).collect();
    let cohort_rows: Vec<Value> = cohorts
        .into_iter()
        .map(|c| json!({ "cohort": c.cohort, "sizes": c.sizes }))
        .collect();

    Ok(Json(json!({
        "shape": "matrix",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": false,
            "notes": ["anonymous_id is used when distinct_id is missing. Events without either ID are excluded"],
        },
        "data": {
            "granularity": granularity,
            "period_labels": period_labels,
            "cohorts": cohort_rows,
        },
    })))
}

// ── /v1/stickiness ──────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct StickinessParams {
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Event that counts as activity, or "any"/omitted for any event.
    #[serde(default)]
    pub event: Option<String>,
    /// day | week (default: day)
    #[serde(default)]
    pub granularity: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// Collapse the `(active_periods, users)` histogram into `(users_total,
/// stickiness_ratio)`. The ratio is the mean active-period fraction across the
/// active base — `mean(active_periods) / total_periods` — clamped to `[0, 1]`.
/// Returns a zero ratio (never a divide-by-zero) when there are no active users.
fn stickiness_summary(histogram: &[(i64, i64)], total_periods: i64) -> (i64, f64) {
    let users_total: i64 = histogram.iter().map(|&(_, users)| users).sum();
    let active_sum: i64 = histogram.iter().map(|&(ap, users)| ap * users).sum();
    let ratio = if users_total > 0 && total_periods > 0 {
        (active_sum as f64 / users_total as f64 / total_periods as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (users_total, ratio)
}

/// Stickiness: within the window, how habitual the active base is. Returns a
/// histogram of identities by distinct-active-period count, the DAU/WAU series,
/// and a derived stickiness ratio. Single-tenant, RBAC-scoped like funnel.
pub async fn stickiness(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<StickinessParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let tenant = tenant.as_str();

    let granularity = match q.granularity.as_deref().unwrap_or("day") {
        g @ ("day" | "week") => g,
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_granularity",
                    "detail": format!("granularity must be day|week, got {other:?}")
                })),
            ));
        }
    };

    // Window is capped by period count so a long lookback can't blow the budget:
    // ~31 days for daily, ~26 weeks for weekly.
    let period_ms: i64 = if granularity == "week" {
        7 * 86_400_000
    } else {
        86_400_000
    };
    let (default_window_ms, max_window_ms): (i64, i64) = if granularity == "week" {
        (12 * 7 * 86_400_000, 26 * 7 * 86_400_000)
    } else {
        (30 * 86_400_000, 31 * 86_400_000)
    };

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(default_window_ms));
    if from_ms >= to_ms
        || DateTime::from_timestamp_millis(from_ms).is_none()
        || DateTime::from_timestamp_millis(to_ms).is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_window"})),
        ));
    }
    if to_ms.saturating_sub(from_ms) > max_window_ms {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "window_too_large",
                "detail": format!(
                    "stickiness {granularity} window may not exceed {} periods",
                    max_window_ms / period_ms
                )
            })),
        ));
    }

    let event = match q.event.as_deref() {
        None | Some("any") | Some("") => None,
        Some(name) => Some(name),
    };

    let result = state
        .store
        .stickiness(&StickinessQuery {
            tenant,
            event,
            granularity,
            from_ms,
            to_ms,
        })
        .await
        .map_err(|e| store_error("stickiness", e))?;

    // Derive scalars from the histogram so the store stays a thin SQL layer.
    // Unix day zero is Thursday, three days after the Monday boundary.
    let offset = if granularity == "week" {
        3 * 86_400_000
    } else {
        0
    };
    let bucket = |ms: i64| (ms + offset).div_euclid(period_ms);
    let total_periods = bucket(to_ms - 1) - bucket(from_ms) + 1;
    let (users_total, stickiness_ratio) = stickiness_summary(&result.histogram, total_periods);

    let histogram: Vec<Value> = result
        .histogram
        .iter()
        .map(|&(active_periods, users)| json!({ "active_periods": active_periods, "users": users }))
        .collect();
    let period_active: Vec<Value> = result
        .period_active
        .iter()
        .map(|&(t, active)| json!({ "t": t, "active": active }))
        .collect();

    Ok(Json(json!({
        "shape": "stickiness",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": false,
            "notes": ["anonymous_id is used when distinct_id is missing. Events without either ID are excluded"],
        },
        "data": {
            "granularity": granularity,
            "total_periods": total_periods,
            "users_total": users_total,
            "stickiness_ratio": stickiness_ratio,
            "histogram": histogram,
            "period_active": period_active,
        },
    })))
}

// ── /v1/alerts ────────────────────────────────────────────────────────────────

/// Current alert rule states, written by the s10-sentinel cron job. Operators
/// see every rule; scoped roles see only rules pinned to their tenant.
/// Firing history is the `alert.fired` event stream (query it via the usual
/// envelope paths) — this endpoint is the "what is red right now" read.
pub async fn alerts(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let rows = state.store.list_alert_states().await.map_err(db_error)?;

    let visible: Vec<Value> = rows
        .into_iter()
        .filter(|r| match &principal.tenant {
            Some(scoped) => &r.tenant_id == scoped,
            None => true,
        })
        .map(|r| {
            json!({
                "rule_id": r.rule_id,
                "tenant_id": r.tenant_id,
                "status": r.status,
                "since_ms": r.since_ms,
                "last_value": r.last_value,
                "last_eval_ms": r.last_eval_ms,
                "last_notified_ms": r.last_notified_ms,
                "title": r.title,
                "severity": r.severity,
                "runbook_url": r.runbook_url,
                "threshold": r.threshold,
                "comparison": r.comparison,
            })
        })
        .collect();

    let firing = visible.iter().filter(|a| a["status"] == "firing").count();
    Ok(Json(json!({
        "shape": "alerts",
        "meta": { "count": visible.len(), "firing": firing },
        "data": { "alerts": visible },
    })))
}

// ── /v1/issues ────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct IssuesParams {
    /// Operators may pin a single tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Max issue groups (default 100, clamped to MAX_QUERY_LIMIT).
    #[serde(default)]
    pub limit: Option<i64>,
}

/// Sentry-style issue list. Bugs and classified generation failures are grouped by fingerprint, with
/// counts, first/last seen, affected users, the latest sample and the stored
/// verdict. Only aggregates and ids are returned, never stack or body text.
/// To see those, open the sample envelope, which applies the usual role
/// redaction. This replaces the older /v1/bugs "latest 50" list.
pub async fn issues(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<IssuesParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;

    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(30 * 86_400_000));
    let limit = q.limit.unwrap_or(100).clamp(1, MAX_QUERY_LIMIT);

    let rows = state
        .store
        .issues(tenant.as_str(), from_ms, to_ms, limit)
        .await
        .map_err(db_error)?;

    let truncated = rows.len() as i64 == limit;
    let issues: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            // A resolved issue seen again after its verdict is a regression —
            // computed here so every reader agrees on the rule.
            let regressed = r.status == "resolved" && r.last_seen_ms > r.status_updated_ms;
            json!({
                "fingerprint": r.fingerprint,
                "title": r.title,
                "count": r.count,
                "first_seen_ms": r.first_seen_ms,
                "last_seen_ms": r.last_seen_ms,
                "affected_users": r.affected_users,
                "latest_signal_id": r.latest_signal_id,
                "severity": r.severity,
                "status": if regressed && r.fingerprint.starts_with("ai-") { "open" } else { &r.status },
                "status_updated_ms": r.status_updated_ms,
                "regressed": regressed,
            })
        })
        .collect();

    Ok(Json(json!({
        "shape": "issues",
        "meta": {
            "tenant": tenant,
            "from_ms": from_ms,
            "to_ms": to_ms,
            "truncated": truncated,
            "notes": [],
        },
        "data": { "issues": issues },
    })))
}

// ── /v1/files/evidence ────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct FileEvidenceParams {
    /// Operators must pin a tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// Errors of one service, joined to the source files they passed through.
///
/// It takes no path. The answer holds every file, so a reader that looks at
/// private code never has to tell us which file it is looking at. It returns
/// counts, titles and paths, and never a stack or a person.
pub async fn file_evidence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<FileEvidenceParams>,
) -> Result<Json<s10_core::file_evidence::FileEvidence>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let service = required_text("service", q.service)?;
    let to_ms = q.to_ms.unwrap_or_else(|| Utc::now().timestamp_millis());
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(30 * 86_400_000));
    if from_ms >= to_ms
        || DateTime::from_timestamp_millis(from_ms).is_none()
        || DateTime::from_timestamp_millis(to_ms).is_none()
    {
        return Err(bad_request(
            "invalid_window",
            "from_ms must be before to_ms",
        ));
    }
    let rows = state
        .store
        .file_evidence(&tenant, &service, from_ms, to_ms)
        .await
        .map_err(db_error)?;
    Ok(Json(s10_core::file_evidence::build(
        &service, from_ms, to_ms, &rows,
    )))
}

fn bad_request(error: &str, detail: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": error, "detail": detail })),
    )
}

/// The longest name, version or path a request may carry.
const MAX_TEXT: usize = 512;

/// Trimmed text that is present, short enough and free of control characters.
fn required_text(name: &str, value: Option<String>) -> Result<String, (StatusCode, Json<Value>)> {
    optional_text(name, value)?
        .ok_or_else(|| bad_request("missing_field", &format!("{name} is required")))
}

fn optional_text(
    name: &str,
    value: Option<String>,
) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    let value = value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    if value
        .as_ref()
        .is_some_and(|v| v.len() > MAX_TEXT || v.chars().any(char::is_control))
    {
        return Err(bad_request(
            "invalid_field",
            &format!("{name} is not valid"),
        ));
    }
    Ok(value)
}

// ── /v1/architecture ──────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ArchitectureParams {
    /// Operators must pin a tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// The window for calls and changes. The last seven days when left out.
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// What this tenant's system depends on: providers, domains, hostnames and our
/// own services, with how we know each link.
pub async fn architecture(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ArchitectureParams>,
) -> Result<Json<s10_core::architecture::Architecture>, (StatusCode, Json<Value>)> {
    const DAY_MS: i64 = 86_400_000;
    let principal = resolve(&headers, &state.config)?;
    if matches!(principal.role, Role::Viewer) {
        // Hostnames and what stands behind them help somebody plan an attack.
        return Err(forbidden("role", "viewers may not read the architecture"));
    }
    let tenant = pin_single_tenant(&principal, q.tenant_id.as_deref())?;
    let now_ms = Utc::now().timestamp_millis();
    let to_ms = q.to_ms.unwrap_or(now_ms);
    let from_ms = q
        .from_ms
        .unwrap_or_else(|| to_ms.saturating_sub(7 * DAY_MS));
    if from_ms >= to_ms
        || DateTime::from_timestamp_millis(from_ms).is_none()
        || DateTime::from_timestamp_millis(to_ms).is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_window", "detail": "from_ms must be before to_ms"})),
        ));
    }
    let (snapshots, calls) = state
        .store
        .architecture(&tenant, now_ms - 30 * DAY_MS, from_ms, to_ms)
        .await
        .map_err(db_error)?;
    Ok(Json(s10_core::architecture::build(
        snapshots, &calls, from_ms, to_ms, now_ms,
    )))
}

#[derive(Deserialize)]
pub struct ProductionIssuesBody {
    tenants: Vec<String>,
    from_ms: i64,
    to_ms: i64,
}

pub async fn production_issues(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut q): Json<ProductionIssuesBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    if principal.role != Role::Operator || principal.tenant.is_some() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "operator_required"})),
        ));
    }
    q.tenants.sort_unstable();
    q.tenants.dedup();
    if q.tenants.len() > 10_000
        || q.from_ms >= q.to_ms
        || q.to_ms.saturating_sub(q.from_ms) > 86_400_000
        || DateTime::from_timestamp_millis(q.from_ms).is_none()
        || DateTime::from_timestamp_millis(q.to_ms).is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_production_query"})),
        ));
    }
    let rows = state
        .store
        .production_issues(&q.tenants, q.from_ms, q.to_ms, 101)
        .await
        .map_err(db_error)?;
    let has_more = rows.len() > 100;
    let issues: Vec<_> = rows
        .into_iter()
        .take(100)
        .map(|(tenant, row, kind)| {
            json!({
                "tenant": tenant, "occurrence_kind": kind,
                "fingerprint": row.fingerprint, "title": row.title, "count": row.count,
                "first_seen_ms": row.first_seen_ms, "last_seen_ms": row.last_seen_ms,
                "affected_users": row.affected_users, "latest_signal_id": row.latest_signal_id,
                "severity": row.severity, "status": row.status,
                "regressed": row.status == "resolved" && row.last_seen_ms > row.status_updated_ms
            })
        })
        .collect();
    Ok(Json(json!({ "issues": issues, "has_more": has_more })))
}

#[derive(Debug, Deserialize)]
pub struct IssueStateBody {
    /// Operators must pin the tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    pub fingerprint: String,
    /// open | resolved | ignored
    pub status: String,
}

/// Set the verdict on one issue group. Viewers may not change state.
pub async fn set_issue_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<IssueStateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    if matches!(principal.role, Role::Viewer) {
        return Err(forbidden("role", "viewers may not change issue state"));
    }
    let tenant = pin_single_tenant(&principal, body.tenant_id.as_deref())?;

    if !matches!(body.status.as_str(), "open" | "resolved" | "ignored") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_status",
                "detail": "status must be open|resolved|ignored",
            })),
        ));
    }
    if body.fingerprint.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_fingerprint", "detail": "fingerprint is required" })),
        ));
    }

    state
        .store
        .upsert_issue_state(tenant.as_str(), body.fingerprint.trim(), &body.status)
        .await
        .map_err(db_error)?;

    Ok(Json(json!({
        "ok": true,
        "tenant": tenant,
        "fingerprint": body.fingerprint.trim(),
        "status": body.status,
    })))
}

// ── /v1/bugs ──────────────────────────────────────────────────────────────────

pub async fn bugs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let tenant = require_tenant(&headers, &state.config.query_keys)?;

    let rows = state.store.recent_bugs(tenant).await.map_err(|e| {
        tracing::error!(error = %e, "bugs query failed");
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "db", "detail": e.to_string() })),
        )
    })?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let parsed: Value = serde_json::from_str(&r.envelope).unwrap_or(json!(r.envelope));
            json!({
                "signal_id": r.signal_id,
                "ingested_at_ms": r.ingested_at_ms,
                "envelope": parsed,
            })
        })
        .collect();

    Ok(Json(json!({ "bugs": items })))
}

// ── /v1/admin/* — RBAC-scoped query API ───────────────────────────────────────
//
// A bearer token resolves to a `Principal` (operator, tenant_admin or viewer).
// Operators can see every tenant. Tenant admins are pinned to their tenant.
// Viewers are pinned to their tenant too, and only see their own envelopes in
// full. Their coworkers' signals come back anonymized.

fn resolve(
    headers: &HeaderMap,
    config: &s10_core::config::S10Config,
) -> Result<Principal, (StatusCode, Json<Value>)> {
    let principal = authenticate(headers, config).ok_or((
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "unauthorized" })),
    ))?;
    // Honor an optional `X-S10-Act-As` downgrade so a higher-privileged caller
    // can preview a lesser role's view.
    apply_act_as(headers, principal).map_err(|e| match e {
        ActAsError::UnknownRole(r) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unknown_act_as_role", "detail": r })),
        ),
        ActAsError::Escalation { from, to } => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "act_as_escalation",
                "detail": format!("a {} key may not act as {}", from.as_str(), to.as_str()),
            })),
        ),
        ActAsError::TenantRequired => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "act_as_tenant_required",
                "detail": "X-S10-Act-As-Tenant is required when an operator acts as a tenant-scoped role",
            })),
        ),
    })
}

/// Gate an endpoint behind a cross-tenant admin key. Operational endpoints that
/// expose raw, cross-tenant tables use this instead of the role-scoped `resolve`
/// path — these tables have no per-tenant view.
fn require_admin(
    headers: &HeaderMap,
    keys: &HashSet<String>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if authenticate_admin(headers, keys) {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        ))
    }
}

fn forbidden(code: &str, detail: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "error": code, "detail": detail })),
    )
}

/// Pin the query to what the principal's role is allowed to see. Operators are
/// unrestricted; tenant admins and viewers are forced onto their own tenant and
/// rejected if they ask for another. Viewers may not filter on envelope
/// attributes — that is envelope-level access they do not have.
fn scope_query(
    principal: &Principal,
    q: &mut EnvelopeQuery,
) -> Result<(), (StatusCode, Json<Value>)> {
    match principal.role {
        Role::Operator => {}
        Role::TenantAdmin | Role::Viewer => {
            if let Some(requested) = &q.tenant_id {
                if Some(requested) != principal.tenant.as_ref() {
                    return Err(forbidden(
                        "tenant_scope",
                        "this key may only query its own tenant",
                    ));
                }
            }
            q.tenant_id = principal.tenant.clone();
        }
    }
    if principal.role == Role::Viewer && !q.attribute_filters.is_empty() {
        return Err(forbidden(
            "attribute_filters_forbidden",
            "viewers may not filter on envelope attributes",
        ));
    }
    Ok(())
}

/// JSON body shared by `/v1/admin/query` and `/v1/admin/aggregate`.
#[derive(Debug, Default, Deserialize)]
pub struct AdminQueryBody {
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Tenants to exclude from the result (e.g. `s10-console` self-telemetry).
    /// The console sets this on cross-tenant report queries only.
    #[serde(default)]
    pub tenant_exclusions: Vec<String>,
    /// Omit automatic events before sorting, counting or limiting.
    #[serde(default)]
    pub report_only: bool,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Whitelisted JSON-path equality filters: `name`, `severity`,
    /// `identity.distinct_id`, `attributes.<key>`.
    #[serde(default)]
    pub attribute_filters: HashMap<String, String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    /// `newest` (default) | `oldest`
    #[serde(default)]
    pub order: Option<String>,
    /// Required by `/v1/admin/aggregate`: `tenant | kind | name | hour | day`.
    #[serde(default)]
    pub group_by: Option<String>,
}

impl AdminQueryBody {
    fn to_envelope_query(&self) -> EnvelopeQuery {
        let order = match self.order.as_deref() {
            Some("oldest") => SortOrder::Oldest,
            _ => SortOrder::Newest,
        };
        EnvelopeQuery {
            tenant_id: self.tenant_id.clone(),
            tenant_exclusions: self.tenant_exclusions.clone(),
            report_only: self.report_only,
            kind: self.kind.clone(),
            name: self.name.clone(),
            from_ms: self.from_ms,
            to_ms: self.to_ms,
            attribute_filters: self
                .attribute_filters
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            limit: self.limit.unwrap_or(100),
            offset: self.offset.unwrap_or(0),
            order,
        }
    }
}

/// Window `/v1/admin/aggregate` counts when the caller gives no `from_ms`.
/// Without it the count scans every envelope ever stored, which grew slow
/// enough in production to fail with a 502.
pub const AGGREGATE_DEFAULT_WINDOW_MS: i64 = 7 * 86_400_000;

/// Give an aggregate with no lower bound the default window, ending at `to_ms`
/// when the caller set one and at `now_ms` otherwise. Returns whether the
/// default was applied. An explicit `from_ms` is always kept.
fn apply_default_aggregate_window(q: &mut EnvelopeQuery, now_ms: i64) -> bool {
    if q.from_ms.is_some() {
        return false;
    }
    let end_ms = q.to_ms.unwrap_or(now_ms);
    q.from_ms = Some(end_ms.saturating_sub(AGGREGATE_DEFAULT_WINDOW_MS));
    true
}

/// True when Postgres cancelled the statement for running past its
/// `statement_timeout`. SQLSTATE 57014 alone also covers operator cancels, so
/// this matches the message Postgres gives for the timeout case only.
fn is_statement_timeout(e: &anyhow::Error) -> bool {
    format!("{e:#}").contains("canceling statement due to statement timeout")
}

fn db_error(e: anyhow::Error) -> (StatusCode, Json<Value>) {
    store_error("admin", e)
}

/// Log a failed read and map it to a response. `report` names it in the log.
fn store_error(report: &str, e: anyhow::Error) -> (StatusCode, Json<Value>) {
    let msg = e.to_string();
    // Whitelist rejections from attr_path_to_sql are caller errors, not DB faults.
    if msg.contains("attribute filter") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_filter", "detail": msg })),
        );
    }
    if is_statement_timeout(&e) {
        tracing::warn!(error = %format!("{e:#}"), "{report} query timed out");
        return (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({
                "error": "query_timeout",
                "detail": "the query ran past its time limit; narrow the time range or add a filter",
            })),
        );
    }
    // `{e:#}` keeps the cause chain: the top context alone names only the step.
    tracing::error!(error = %format!("{e:#}"), "{report} query failed");
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({ "error": "query_failed", "detail": msg })),
    )
}

pub async fn admin_query(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AdminQueryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let mut q = body.to_envelope_query();
    scope_query(&principal, &mut q)?;

    let rows = state.store.query_envelopes(&q).await.map_err(db_error)?;
    let items = rbac::redact_rows(&principal, rows);

    Ok(Json(json!({
        "role": principal.role.as_str(),
        "count": items.len(),
        "rows": items,
    })))
}

// ── /v1/correlate ────────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub struct CorrelateParams {
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub distinct_id: Option<String>,
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Window applied only to a `distinct_id` anchor (default 24h).
    #[serde(default)]
    pub window_ms: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// How far back a `distinct_id` correlation looks by default: one day.
/// (Careful: `24 * 86_400_000` would be 24 *days*.)
pub const CORRELATE_DEFAULT_WINDOW_MS: i64 = 86_400_000;

/// Cross-signal correlation: every signal sharing one `trace_id` OR one
/// `distinct_id`, pivoted by kind. Runs the RBAC path — because `distinct_id`
/// is an identity pivot, viewers hit `scope_query`'s `attribute_filters_forbidden`
/// (403) and cannot correlate on identity. Rows are redacted per role.
pub async fn correlate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CorrelateParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;

    // Exactly one anchor.
    let (anchor_path, anchor_value, anchor_type) = match (&q.trace_id, &q.distinct_id) {
        (Some(t), None) if !t.trim().is_empty() => {
            ("trace_context.trace_id", t.clone(), "trace_id")
        }
        (None, Some(d)) if !d.trim().is_empty() => {
            ("identity.distinct_id", d.clone(), "distinct_id")
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "bad_request",
                    "detail": "exactly one of trace_id or distinct_id is required",
                })),
            ));
        }
    };

    let now_ms = Utc::now().timestamp_millis();
    // trace_id is self-bounding; distinct_id is windowed to bound the scan.
    let (from_ms, to_ms) = if anchor_type == "distinct_id" {
        let to = q.to_ms.unwrap_or(now_ms);
        let window = q.window_ms.unwrap_or(CORRELATE_DEFAULT_WINDOW_MS).max(0);
        (q.from_ms.unwrap_or_else(|| to.saturating_sub(window)), to)
    } else {
        (q.from_ms.unwrap_or(0), q.to_ms.unwrap_or(now_ms))
    };

    let mut envq = EnvelopeQuery {
        tenant_id: q.tenant_id.clone(),
        from_ms: Some(from_ms),
        to_ms: Some(to_ms),
        attribute_filters: vec![(anchor_path.to_string(), anchor_value.clone())],
        order: SortOrder::Oldest,
        limit: q.limit.unwrap_or(200).clamp(1, MAX_QUERY_LIMIT),
        ..Default::default()
    };
    // Pins tenant for non-operators and 403s a viewer (attribute_filters set).
    scope_query(&principal, &mut envq)?;

    let rows = state.store.query_envelopes(&envq).await.map_err(db_error)?;
    let items = rbac::redact_rows(&principal, rows);
    let pivot = pivot_by_kind(&items);

    Ok(Json(json!({
        "shape": "correlation",
        "meta": {
            "role": principal.role.as_str(),
            "anchor": { "type": anchor_type, "value": anchor_value },
            "count": items.len(),
        },
        "data": pivot,
    })))
}

/// Pivot redacted envelope rows by kind, with a summary breakdown. Pure so it
/// can be unit-tested without a DB.
fn pivot_by_kind(items: &[Value]) -> Value {
    let mut by_kind: HashMap<String, Vec<Value>> = HashMap::new();
    for item in items {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        by_kind.entry(kind).or_default().push(item.clone());
    }
    let kind_breakdown: HashMap<String, usize> =
        by_kind.iter().map(|(k, v)| (k.clone(), v.len())).collect();
    json!({
        "by_kind": by_kind,
        "summary": { "kind_breakdown": kind_breakdown, "total": items.len() },
    })
}

pub async fn admin_aggregate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AdminQueryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;

    let group_by = match body.group_by.as_deref() {
        Some("tenant") => GroupBy::Tenant,
        Some("kind") => GroupBy::Kind,
        Some("name") => GroupBy::Name,
        Some("hour") => GroupBy::Hour,
        Some("day") => GroupBy::Day,
        Some("category") => GroupBy::Category,
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_group_by",
                    "detail": format!(
                        "group_by must be one of tenant|kind|name|hour|day|category, got {other:?}"
                    )
                })),
            ));
        }
    };
    let mut q = body.to_envelope_query();
    scope_query(&principal, &mut q)?;
    let window_defaulted =
        apply_default_aggregate_window(&mut q, chrono::Utc::now().timestamp_millis());

    let groups = state
        .store
        .aggregate_envelopes(&q, group_by)
        .await
        .map_err(db_error)?;

    // A viewer aggregating by name would otherwise see raw coworker routes —
    // fuzz the keys and re-merge so counts for ID-bearing routes stay summed.
    let items: Vec<Value> = if principal.role == Role::Viewer && group_by == GroupBy::Name {
        let mut merged: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
        for g in groups {
            *merged.entry(rbac::fuzz_route(&g.key)).or_default() += g.count;
        }
        merged
            .into_iter()
            .map(|(key, count)| json!({ "key": key, "count": count }))
            .collect()
    } else {
        groups
            .into_iter()
            .map(|g| json!({ "key": g.key, "count": g.count }))
            .collect()
    };

    Ok(Json(json!({
        "role": principal.role.as_str(),
        "group_by": body.group_by,
        // The window actually counted, so a defaulted bound is never mistaken
        // for all-time totals. `to_ms` is null when the window is open-ended.
        "window": {
            "from_ms": q.from_ms,
            "to_ms": q.to_ms,
            "defaulted": window_defaulted,
        },
        "groups": items,
    })))
}

pub async fn admin_tenants(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;

    let tenants = state
        .tenants
        .get(state.store.as_ref())
        .await
        .map_err(db_error)?;

    // Operators see every tenant; tenant admins and viewers see only their own.
    let items: Vec<Value> = tenants
        .into_iter()
        .filter(|t| match &principal.tenant {
            None => true,
            Some(scoped) => &t.tenant_id == scoped,
        })
        .map(|t| {
            json!({
                "tenant_id": t.tenant_id,
                "count": t.count,
                "first_seen_ms": t.first_seen_ms,
                "last_seen_ms": t.last_seen_ms,
            })
        })
        .collect();

    // Age of the served snapshot so a reader can tell fresh from last-known.
    let snapshot_age_s = state.tenants.age().map(|d| d.as_secs());

    Ok(Json(json!({
        "role": principal.role.as_str(),
        "tenants": items,
        "count_window_ms": TENANT_COUNT_WINDOW_MS,
        "snapshot_age_s": snapshot_age_s,
    })))
}

/// Query params for the admin ops endpoints.
#[derive(Debug, Deserialize)]
pub struct AdminLimitParams {
    /// Max rows returned (default 100, clamped to MAX_QUERY_LIMIT by the store).
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn admin_rejections(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AdminLimitParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&headers, &state.config.admin_keys)?;

    let rows = state
        .store
        .recent_rejections(q.limit.unwrap_or(100))
        .await
        .map_err(db_error)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "tenant_id": r.tenant_id,
                "kind": r.kind,
                "name": r.name,
                "reason": r.reason,
                "signal_id": r.signal_id,
                "distinct_combos": r.distinct_combos,
                "attribute_keys": r.attribute_keys,
                "rejected_at_ms": r.rejected_at_ms,
            })
        })
        .collect();

    Ok(Json(json!({ "count": items.len(), "rejections": items })))
}

pub async fn admin_scrub_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AdminLimitParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&headers, &state.config.admin_keys)?;

    let rows = state
        .store
        .recent_scrub_events(q.limit.unwrap_or(100))
        .await
        .map_err(db_error)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "tenant_id": r.tenant_id,
                "kind": r.kind,
                "signal_id": r.signal_id,
                "rule_label": r.rule_label,
                "hits": r.hits,
                "occurred_at_ms": r.occurred_at_ms,
            })
        })
        .collect();

    Ok(Json(json!({ "count": items.len(), "scrub_events": items })))
}

// ── /v1/admin/envelope/:signal_id ────────────────────────────────────────────

pub async fn admin_get_envelope(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signal_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;

    // Tenant-scoped roles may only fetch envelopes from their own tenant.
    let tenant_filter = principal.tenant.as_deref();

    let envelope = state
        .store
        .get_envelope(tenant_filter, &signal_id)
        .await
        .map_err(db_error)?;

    // A viewer may only open their own envelopes. For anyone else's we answer
    // 404 rather than 403 so the endpoint doesn't confirm the signal exists.
    let envelope = envelope.filter(|env| rbac::can_see_full_envelope(&principal, env));

    match envelope {
        None => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "not_found", "signal_id": signal_id })),
        )),
        Some(env) => Ok(Json(json!({
            "role": principal.role.as_str(),
            "signal_id": signal_id,
            "envelope": env,
        }))),
    }
}

// ── /v1/log-signals — readable content of `log`-kind signals ──────────────────
//
// Reads the logs you ingest as `kind:"log"` signals. We pull out the message,
// severity, body, stack and structured body instead of returning the raw
// envelope. Access is by tenant ownership: anyone scoped to a tenant
// (operator, tenant admin, or a tenant-keyed viewer) reads that tenant's logs
// in full, because they are the tenant's own logs. An operator can narrow to
// one tenant with `?tenant=`, or leave it out to read every tenant.
//
// Not to be confused with `/v1/logs`, which proxies Azure Monitor container
// logs that line up in time with a signal.

#[derive(Debug, Deserialize)]
pub struct LogSignalsParams {
    /// Operator-only narrowing to a single tenant. Tenant-scoped keys ignore an
    /// override that names another tenant (rejected as out-of-scope).
    #[serde(default)]
    pub tenant: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// Max rows (default 200, clamped to MAX_QUERY_LIMIT).
    #[serde(default)]
    pub limit: Option<i64>,
    /// `newest` (default) | `oldest`
    #[serde(default)]
    pub order: Option<String>,
}

/// Lift the human-readable content out of a `log`-kind envelope. Absent fields
/// come back as JSON `null` so the shape is stable for the console reader.
fn to_log_record(row: &EnvelopeRow) -> Value {
    let env: Value = serde_json::from_str(&row.envelope).unwrap_or(Value::Null);
    let occurred_at_ms = env
        .get("occurred_at")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(row.ingested_at_ms);
    json!({
        "signal_id": row.signal_id,
        "tenant_id": row.tenant_id,
        "occurred_at_ms": occurred_at_ms,
        "ingested_at_ms": row.ingested_at_ms,
        "severity": env.get("severity"),
        "category": env.get("category"),
        "source": env.get("source"),
        "message": env.get("name"),
        "body": env.get("body"),
        "stack": env.pointer("/log/stack"),
        "structured_body": env.pointer("/log/structured_body"),
        "attributes": env.get("attributes"),
    })
}

pub async fn log_signals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<LogSignalsParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;

    // Tenant ownership: a tenant-scoped principal is pinned to its own tenant and
    // rejected if it asks for another; an operator may narrow to one tenant or,
    // by omitting `tenant`, read across all tenants.
    let tenant_id = match &principal.tenant {
        Some(scoped) => {
            if let Some(requested) = &params.tenant {
                if requested != scoped {
                    return Err(forbidden(
                        "tenant_scope",
                        "this key may only read its own tenant's logs",
                    ));
                }
            }
            Some(scoped.clone())
        }
        None => params.tenant.clone(),
    };

    let order = match params.order.as_deref() {
        Some("oldest") => SortOrder::Oldest,
        _ => SortOrder::Newest,
    };
    let limit = params.limit.unwrap_or(200).clamp(1, MAX_QUERY_LIMIT);

    let q = EnvelopeQuery {
        tenant_id: tenant_id.clone(),
        tenant_exclusions: Vec::new(),
        report_only: false,
        kind: Some("log".to_string()),
        name: None,
        from_ms: params.from_ms,
        to_ms: params.to_ms,
        attribute_filters: Vec::new(),
        limit,
        offset: 0,
        order,
    };

    let rows = state.store.query_envelopes(&q).await.map_err(db_error)?;
    let logs: Vec<Value> = rows.iter().map(to_log_record).collect();

    Ok(Json(json!({
        "role": principal.role.as_str(),
        "tenant": tenant_id,
        "count": logs.len(),
        "logs": logs,
    })))
}

// ── /v1/logs ──────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct TenantLogsParams {
    pub signal_id: String,
    pub window_ms: Option<u64>,
    /// Operators must name the tenant; scoped keys use their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
}

/// Default and largest half-window, either side of the signal, for `/v1/logs`.
const LOGS_DEFAULT_WINDOW_MS: u64 = 60_000;
const LOGS_MAX_WINDOW_MS: u64 = 3_600_000;
/// Most log lines one `/v1/logs` call returns.
const LOGS_MAX_LINES: usize = 500;

/// The `[start, end]` time range to search for logs around a signal. The
/// half-window is capped at an hour, so a huge `window_ms` can neither scan
/// the whole workspace nor overflow the date math (which used to panic).
pub fn log_window(
    occurred_at: DateTime<Utc>,
    window_ms: Option<u64>,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let half_ms = window_ms
        .unwrap_or(LOGS_DEFAULT_WINDOW_MS)
        .min(LOGS_MAX_WINDOW_MS);
    let half = Duration::milliseconds(half_ms as i64);
    (
        occurred_at.checked_sub_signed(half).unwrap_or(occurred_at),
        occurred_at.checked_add_signed(half).unwrap_or(occurred_at),
    )
}

/// Fetch Azure Monitor ContainerApp console logs correlated to a signal by time window.
/// Requires AZURE_MONITOR_WORKSPACE_MAP to be configured for the tenant; returns
/// `no_log_source` if no workspace is mapped.
pub async fn tenant_logs(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(params): Query<TenantLogsParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    // Same auth as the other /v1 routes, so the MCP server's admin key (with
    // act-as headers) works here. Per-tenant query keys alone are not enough:
    // the MCP `get_logs` tool would get a 401 on every call.
    let principal = resolve(&headers, &state.config)?;
    if principal.role == Role::Viewer {
        return Err(forbidden("role", "viewers can't read infrastructure logs"));
    }
    let tenant = pin_single_tenant(&principal, params.tenant_id.as_deref())?;
    let tenant_id = tenant.as_str();

    let workspace_id = state
        .config
        .azure_monitor_workspace_map
        .get(tenant_id)
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "no_log_source" })),
            )
        })?;

    // Fetch the envelope to get occurred_at.
    let envelope = state
        .store
        .get_envelope(Some(tenant_id), &params.signal_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "get_envelope for logs failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "db", "detail": e.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "signal_not_found" })),
            )
        })?;

    // Parse occurred_at from the envelope JSON.
    let occurred_at: DateTime<Utc> = envelope
        .get("occurred_at")
        .or_else(|| envelope.get("ingested_at"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .ok_or_else(|| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": "envelope_missing_timestamp" })),
            )
        })?;

    let (start, end) = log_window(occurred_at, params.window_ms);
    let window_ms = (end - start).num_milliseconds() / 2;
    let t_start = start.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let t_end = end.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();

    // Obtain Azure bearer token.
    let bearer = if state.config.azure_monitor_use_managed_identity {
        get_msi_token(&state.http_client, "https://api.loganalytics.io/")
            .await
            .map_err(|e| {
                // Handled upstream-auth failure (IMDS / managed identity), not a
                // bug in this service — warn (Sentry breadcrumb), not error (event).
                tracing::warn!(error = %e, "MSI token fetch failed");
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": "log_source_auth_error" })),
                )
            })?
    } else {
        state
            .config
            .azure_monitor_api_key
            .as_deref()
            .unwrap_or("")
            .to_string()
    };

    // Build the KQL query.
    let kql = format!(
        "ContainerAppConsoleLogs_CL \
         | where TimeGenerated between (datetime({t_start}) .. datetime({t_end})) \
         | project TimeGenerated, ContainerName_s, Log_s \
         | order by TimeGenerated asc \
         | take {LOGS_MAX_LINES}"
    );

    let url = format!("https://api.loganalytics.io/v1/workspaces/{workspace_id}/query");

    // Call Azure Monitor Logs API with a 4-second timeout.
    let azure_resp = state
        .http_client
        .post(&url)
        .bearer_auth(&bearer)
        .header("Content-Type", "application/json")
        .json(&json!({ "query": kql }))
        .timeout(std::time::Duration::from_secs(4))
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "Azure Monitor request failed or timed out");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "log_source_degraded" })),
            )
        })?;

    let azure_status = azure_resp.status();
    if azure_status == 401 || azure_status == 403 {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_auth_error" })),
        ));
    }
    if azure_status.is_server_error() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_degraded" })),
        ));
    }
    if !azure_status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_degraded" })),
        ));
    }

    let body: Value = azure_resp.json().await.map_err(|e| {
        tracing::warn!(error = %e, "failed to parse Azure Monitor response");
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "log_source_degraded" })),
        )
    })?;

    // Extract rows from tables[0].rows — each is [timestamp, container_name, log_s].
    let rows = body
        .pointer("/tables/0/rows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let lines: Vec<Value> = rows
        .iter()
        .take(LOGS_MAX_LINES)
        .filter_map(|row| {
            let arr = row.as_array()?;
            let time = arr.first()?.as_str().unwrap_or("");
            let container = arr.get(1)?.as_str().unwrap_or("");
            let raw_log = arr.get(2)?.as_str().unwrap_or("");
            // Same PII scrubber ingest uses (emails, tokens, IPs, ...). This
            // used to be two ad-hoc regexes that let most of that through.
            Some(json!({
                "time": time,
                "container": container,
                "log": s10_core::scrub::scrub(raw_log),
            }))
        })
        .collect();

    Ok(Json(json!({
        "lines": lines,
        "correlation": "time_window",
        "window_ms": window_ms,
        "tenant": tenant_id,
        "signal_id": params.signal_id,
    })))
}

/// Fetch a bearer token for the container's managed identity.
///
/// Azure Container Apps (like App Service / Functions) exposes managed identity
/// via the injected `IDENTITY_ENDPOINT` + `IDENTITY_HEADER` pair, NOT the classic
/// VM IMDS at `169.254.169.254` — that address is unreachable inside a Container
/// Apps replica. We prefer the injected endpoint when present and fall back to
/// VM IMDS otherwise (local / VM hosts). `AZURE_CLIENT_ID` disambiguates which
/// user-assigned identity to mint a token for. Returns an error (never panics)
/// if the endpoint is unreachable or the response is malformed.
///
/// This mirrors the working implementation in `s10-source-runner`.
pub(crate) async fn get_msi_token(
    http: &reqwest::Client,
    resource: &str,
) -> anyhow::Result<String> {
    let client_id = std::env::var("AZURE_CLIENT_ID").ok();

    let request = match (
        std::env::var("IDENTITY_ENDPOINT"),
        std::env::var("IDENTITY_HEADER"),
    ) {
        (Ok(endpoint), Ok(header)) => {
            let mut url = format!("{endpoint}?api-version=2019-08-01&resource={resource}");
            if let Some(cid) = &client_id {
                url.push_str(&format!("&client_id={cid}"));
            }
            http.get(&url).header("X-IDENTITY-HEADER", header)
        }
        _ => {
            let mut url = format!(
                "http://169.254.169.254/metadata/identity/oauth2/token\
                 ?api-version=2018-02-01&resource={resource}"
            );
            if let Some(cid) = &client_id {
                url.push_str(&format!("&client_id={cid}"));
            }
            http.get(&url).header("Metadata", "true")
        }
    };

    let resp = request
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("MSI token request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow::anyhow!("MSI endpoint returned {status}: {body}"));
    }

    let body: Value = resp
        .json()
        .await
        .map_err(|e| anyhow::anyhow!("MSI response parse error: {e}"))?;

    body.get("access_token")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("MSI response missing access_token field"))
}

// ── Release endpoints ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ReleaseBody {
    /// Operators must pin the tenant; scoped roles are forced to their own.
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// The service name its errors carry.
    #[serde(default)]
    pub service: Option<String>,
    /// The version its errors carry, exactly.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    /// The absolute folder the build ran in.
    #[serde(default)]
    pub build_root: Option<String>,
    /// The service's folder in the repository, for a monorepo.
    #[serde(default)]
    pub path_prefix: Option<String>,
}

/// Record which commit a version was built from. A deploy calls this. The
/// same version again replaces the record.
pub async fn create_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ReleaseBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    if matches!(principal.role, Role::Viewer) {
        return Err(forbidden("role", "viewers may not record a release"));
    }
    let tenant = pin_single_tenant(&principal, body.tenant_id.as_deref())?;
    let release = s10_core::file_evidence::Release {
        service: required_text("service", body.service)?,
        version: required_text("version", body.version)?,
        repo: optional_text("repo", body.repo)?,
        commit_sha: required_text("commit_sha", body.commit_sha)?.to_ascii_lowercase(),
        build_root: optional_text("build_root", body.build_root)?,
        path_prefix: optional_text("path_prefix", body.path_prefix)?,
    };
    if !s10_core::file_evidence::is_full_sha(&release.commit_sha) {
        return Err(bad_request(
            "invalid_field",
            "commit_sha must be the full commit id",
        ));
    }
    if release
        .build_root
        .as_deref()
        .is_some_and(|p| !p.starts_with('/'))
    {
        return Err(bad_request("invalid_field", "build_root must be absolute"));
    }
    if release
        .path_prefix
        .as_deref()
        .is_some_and(|p| p.starts_with('/') || p.split('/').any(|s| s == ".." || s == "."))
    {
        return Err(bad_request(
            "invalid_field",
            "path_prefix must be a folder inside the repository",
        ));
    }
    state
        .store
        .upsert_release(&tenant, &release)
        .await
        .map_err(db_error)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true, "tenant": tenant, "service": release.service,
            "version": release.version, "commit_sha": release.commit_sha,
        })),
    ))
}

pub async fn upload_release_file() -> StatusCode {
    StatusCode::NOT_IMPLEMENTED
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct BugOccurrenceParams {
    tenant_id: Option<String>,
}

pub async fn bug_occurrence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signal_id): Path<String>,
    Query(q): Query<BugOccurrenceParams>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    let mut query = AdminQueryBody {
        tenant_id: q.tenant_id,
        ..Default::default()
    }
    .to_envelope_query();
    scope_query(&principal, &mut query)?;
    let tenant = query.tenant_id.as_deref();
    let env = state
        .store
        .get_envelope(tenant, &signal_id)
        .await
        .map_err(db_error)?;
    // As in the direct envelope lookup: a viewer's 404 must not confirm that
    // another person's signal exists.
    let env =
        env.filter(|env| env["kind"] == "bug" && rbac::can_see_full_envelope(&principal, env));
    let env = env.ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({"error": "not_found"}))))?;
    let row = EnvelopeRow {
        tenant_id: env["tenant_id"]
            .as_str()
            .or(tenant)
            .unwrap_or_default()
            .to_owned(),
        signal_id,
        kind: "bug".into(),
        ingested_at_ms: env["ingested_at"]
            .as_str()
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|date| date.timestamp_millis())
            .unwrap_or_default(),
        envelope: env.to_string(),
    };
    let row = rbac::redact_rows(&principal, vec![row]).pop();
    Ok(Json(json!({"row": row})))
}

pub async fn tenant_daily_volume(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let principal = resolve(&headers, &state.config)?;
    if principal.role != Role::Operator || principal.tenant.is_some() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "operator_required"})),
        ));
    }
    let end = Utc::now().timestamp_millis();
    let start = end - 14 * 86_400_000;
    let rows = state
        .store
        .tenant_daily_volume(start, end)
        .await
        .map_err(db_error)?;
    let mut series = HashMap::<String, Vec<i64>>::new();
    for (tenant, day, count) in rows {
        let index = (day - start.div_euclid(86_400_000)) as usize;
        if index < 15 {
            series.entry(tenant).or_insert_with(|| vec![0; 15])[index] = count;
        }
    }
    Ok(Json(json!({"series": series})))
}

#[cfg(test)]
mod tests {
    #[test]
    fn aggregate_without_a_lower_bound_gets_the_default_window() {
        use super::{apply_default_aggregate_window, EnvelopeQuery, AGGREGATE_DEFAULT_WINDOW_MS};
        let now = 1_800_000_000_000;

        let mut open = EnvelopeQuery::default();
        assert!(apply_default_aggregate_window(&mut open, now));
        assert_eq!(open.from_ms, Some(now - AGGREGATE_DEFAULT_WINDOW_MS));
        assert_eq!(open.to_ms, None);

        // A caller's upper bound anchors the window, so an old `to_ms` still
        // returns the week before it and never an empty range.
        let to = now - 30 * 86_400_000;
        let mut upper_only = EnvelopeQuery {
            to_ms: Some(to),
            ..Default::default()
        };
        assert!(apply_default_aggregate_window(&mut upper_only, now));
        assert_eq!(upper_only.from_ms, Some(to - AGGREGATE_DEFAULT_WINDOW_MS));
        assert_eq!(upper_only.to_ms, Some(to));

        // An explicit lower bound is kept, however wide.
        let mut explicit = EnvelopeQuery {
            from_ms: Some(1),
            ..Default::default()
        };
        assert!(!apply_default_aggregate_window(&mut explicit, now));
        assert_eq!(explicit.from_ms, Some(1));

        let mut extreme = EnvelopeQuery {
            to_ms: Some(i64::MIN),
            ..Default::default()
        };
        assert!(apply_default_aggregate_window(&mut extreme, now));
        assert_eq!(extreme.from_ms, Some(i64::MIN));
    }

    #[test]
    fn statement_timeouts_map_to_504_and_other_faults_stay_502() {
        use super::db_error;
        use axum::http::StatusCode;

        let timeout = anyhow::anyhow!("canceling statement due to statement timeout")
            .context("aggregate_envelopes");
        let (status, body) = db_error(timeout);
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(body.0["error"], "query_timeout");
        assert!(body.0["detail"].as_str().unwrap().contains("time range"));

        // An operator cancelling the query is a fault, and no reason to narrow.
        let cancelled = anyhow::anyhow!("canceling statement due to user request");
        assert_eq!(db_error(cancelled).0, StatusCode::BAD_GATEWAY);

        let (status, body) =
            db_error(anyhow::anyhow!("connection refused").context("aggregate_envelopes"));
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body.0["error"], "query_failed");

        let (status, _) = db_error(anyhow::anyhow!("unsupported attribute filter path: x"));
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn metrics_group_context_keys_are_allowlisted() {
        use super::{parse_metrics_group, MetricsGroup};
        // pathname/route power web-vitals-by-page.
        assert_eq!(
            parse_metrics_group(Some("context.pathname")).unwrap(),
            MetricsGroup::Context("pathname".to_string())
        );
        assert_eq!(
            parse_metrics_group(Some("context.route")).unwrap(),
            MetricsGroup::Context("route".to_string())
        );
        // Identifying context fields can never become group keys.
        assert!(parse_metrics_group(Some("context.ip")).is_err());
        assert!(parse_metrics_group(Some("context.user_agent")).is_err());
        assert!(parse_metrics_group(Some("context.city")).is_err());
        // Existing forms unchanged.
        assert!(matches!(
            parse_metrics_group(Some("attributes.http.route")).unwrap(),
            MetricsGroup::Attribute(_)
        ));
        assert!(matches!(
            parse_metrics_group(None).unwrap(),
            MetricsGroup::Bucket(_)
        ));
    }

    #[test]
    fn timeseries_granularity_picks_bucket_and_limits() {
        use super::TimeseriesPlan;
        let day = 86_400_000;
        let minute = TimeseriesPlan::for_granularity("minute").unwrap();
        use s10_core::store::TimeBucket;
        assert_eq!(minute.bucket, TimeBucket::Minute);
        assert_eq!(minute.max_window_ms, day);

        let hour = TimeseriesPlan::for_granularity("hour").unwrap();
        assert_eq!(hour.bucket, TimeBucket::Hour);
        assert_eq!((hour.default_window_ms, hour.max_window_ms), (day, 7 * day));

        let daily = TimeseriesPlan::for_granularity("day").unwrap();
        assert_eq!(daily.bucket, TimeBucket::Day);
        assert_eq!(
            (daily.default_window_ms, daily.max_window_ms),
            (30 * day, 90 * day)
        );
    }

    #[test]
    fn log_window_is_capped_and_never_panics() {
        use super::log_window;
        let t = chrono::DateTime::from_timestamp_millis(1_760_000_000_000).unwrap();
        let (a, b) = log_window(t, None);
        assert_eq!((b - a).num_milliseconds(), 120_000, "default is ±60s");

        // Values that used to panic chrono (u64 beyond i64, and overflow).
        for huge in [u64::MAX, 9_223_372_036_854_775_808, 10_000_000_000_000_000] {
            let (a, b) = log_window(t, Some(huge));
            assert_eq!((b - a).num_milliseconds(), 2 * 3_600_000, "capped at ±1h");
        }
    }

    #[test]
    fn correlate_default_window_is_one_day() {
        assert_eq!(super::CORRELATE_DEFAULT_WINDOW_MS, 24 * 3_600_000);
    }

    #[test]
    fn unknown_timeseries_granularity_is_rejected() {
        // It used to fall through to hourly and echo "fortnight" back as the interval.
        assert_eq!(super::TimeseriesPlan::for_granularity("fortnight"), None);
        assert_eq!(super::TimeseriesPlan::for_granularity(""), None);
    }

    #[test]
    fn stickiness_summary_ratio_and_totals() {
        use super::stickiness_summary;
        // 3 users active in 1 period, 1 user active in 3, over 10 periods.
        let hist = vec![(1i64, 3i64), (3, 1)];
        let (users, ratio) = stickiness_summary(&hist, 10);
        assert_eq!(users, 4);
        // mean active = (1*3 + 3*1) / 4 = 1.5; ratio = 1.5 / 10 = 0.15.
        assert!((ratio - 0.15).abs() < 1e-9);
        // No active users → zero ratio, never a divide-by-zero.
        assert_eq!(stickiness_summary(&[], 10), (0, 0.0));
        // Defensive clamp: a mean above total_periods can't exceed 1.0.
        assert_eq!(stickiness_summary(&[(20, 1)], 10).1, 1.0);
    }

    #[test]
    fn generation_record_gates_text_by_role() {
        use super::to_generation_record;
        let env = serde_json::json!({
            "occurred_at": "2026-01-01T00:00:10Z",
            "kind": "span",
            "name": "ai.generation",
            "attributes": { "ai.provider": "anthropic", "ai.model": "claude-haiku-4-5", "ai.operation": "avatar.observations" },
            "measurements": { "input_tokens": 120.0, "output_tokens": 80.0 },
            "span": { "start_time": 1000, "end_time": 1450, "status": "ok" },
            "trace_context": { "trace_id": "t1", "span_id": "s1", "parent_span_id": "s0" },
            "body": { "prompt": "who is this visitor?", "completion": "a rustacean" }
        });

        let full = to_generation_record("01HZX", "rust-blog", 1_700_000_000_000, &env, true);
        assert_eq!(full["model"], "claude-haiku-4-5");
        assert_eq!(full["operation"], "avatar.observations");
        assert_eq!(full["input_tokens"], 120);
        // No total_tokens measurement → backfilled from the parts.
        assert_eq!(full["total_tokens"], 200);
        assert_eq!(full["duration_ms"], 450);
        // No recorded cost → estimated from pricing (haiku-4 rates).
        assert_eq!(full["cost_estimated"], true);
        assert!(full["cost_usd"].as_f64().unwrap() > 0.0);
        assert_eq!(full["prompt"], "who is this visitor?");
        assert_eq!(full["text_redacted"], false);

        let redacted = to_generation_record("01HZX", "rust-blog", 1_700_000_000_000, &env, false);
        assert_eq!(redacted["text_redacted"], true);
        assert!(redacted.get("prompt").is_none());
        assert!(redacted.get("completion").is_none());
        // Metadata still present for viewers.
        assert_eq!(redacted["model"], "claude-haiku-4-5");
    }

    #[test]
    fn generation_failure_projection_is_metadata_only() {
        let env = serde_json::json!({"attributes": {"ai.failure.reason": "invalid_tool_schema",
            "ai.failure.stage": "request", "ai.failure.http_status":400,
            "ai.failure.provider_type":"secret exception"}, "body":{"prompt":"secret message"}});
        let rec = super::to_generation_record("id", "tenant", 0, &env, false);
        assert_eq!(rec["failure"]["reason"], "invalid_tool_schema");
        assert_eq!(rec["failure"]["http_status"], 400);
        assert_eq!(rec["failure"]["provider_type"], "unknown");
        assert!(!rec.to_string().contains("secret"));
    }

    #[test]
    fn generation_record_reads_legacy_body_fields() {
        use super::to_generation_record;
        // rust-blog's legacy ai.usage shape put tokens + ai.* keys in body.
        let env = serde_json::json!({
            "occurred_at": "2026-01-01T00:00:10Z",
            "body": {
                "ai.provider": "anthropic", "ai.model": "claude-3-5-sonnet",
                "input_tokens": 10.0, "output_tokens": 5.0, "total_tokens": 15.0
            }
        });
        let rec = to_generation_record("01HZY", "rust-blog", 0, &env, true);
        assert_eq!(rec["provider"], "anthropic");
        assert_eq!(rec["total_tokens"], 15);
        assert_eq!(rec["duration_ms"], serde_json::Value::Null);
    }

    #[test]
    fn llm_cost_dim_parses_known_and_rejects_unknown() {
        use super::parse_llm_cost_dim;
        use s10_core::store::LlmCostDim;
        assert_eq!(parse_llm_cost_dim(None).unwrap(), LlmCostDim::Model);
        assert_eq!(
            parse_llm_cost_dim(Some("model")).unwrap(),
            LlmCostDim::Model
        );
        assert_eq!(
            parse_llm_cost_dim(Some("provider")).unwrap(),
            LlmCostDim::Provider
        );
        assert_eq!(
            parse_llm_cost_dim(Some("model_provider")).unwrap(),
            LlmCostDim::ModelProvider
        );
        assert_eq!(
            parse_llm_cost_dim(Some("operation")).unwrap(),
            LlmCostDim::Operation
        );
        assert_eq!(parse_llm_cost_dim(Some("day")).unwrap(), LlmCostDim::Day);
        assert!(parse_llm_cost_dim(Some("tenant")).is_err());
        assert!(parse_llm_cost_dim(Some("model'; DROP TABLE--")).is_err());
    }

    #[test]
    fn metrics_params_parse_value_and_group() {
        use super::{parse_metrics_group, parse_metrics_value};
        use s10_core::store::{MetricsGroup, MetricsValue, TimeBucket};

        assert_eq!(
            parse_metrics_value(None).unwrap(),
            MetricsValue::SpanDurationMs
        );
        assert_eq!(
            parse_metrics_value(Some("span_duration_ms")).unwrap(),
            MetricsValue::SpanDurationMs
        );
        assert_eq!(
            parse_metrics_value(Some("measurements.latency_ms")).unwrap(),
            MetricsValue::Measurement("latency_ms".into())
        );
        assert!(parse_metrics_value(Some("measurements.")).is_err());
        assert!(parse_metrics_value(Some("body.prompt")).is_err());

        assert_eq!(
            parse_metrics_group(None).unwrap(),
            MetricsGroup::Bucket(TimeBucket::Hour)
        );
        assert_eq!(
            parse_metrics_group(Some("bucket:day")).unwrap(),
            MetricsGroup::Bucket(TimeBucket::Day)
        );
        assert_eq!(
            parse_metrics_group(Some("attributes.http.route")).unwrap(),
            MetricsGroup::Attribute("http.route".into())
        );
        assert!(parse_metrics_group(Some("identity.distinct_id")).is_err());
        assert!(parse_metrics_group(Some("bucket:fortnight")).is_err());
    }

    #[test]
    fn funnel_steps_enforce_2_to_8_bound() {
        use super::parse_funnel_steps;
        // Below the lower bound.
        assert!(parse_funnel_steps("").is_none());
        assert!(parse_funnel_steps("signup").is_none());
        // Within bounds, trimmed and empties dropped.
        assert_eq!(
            parse_funnel_steps(" signup , checkout ,, ").unwrap(),
            vec!["signup".to_string(), "checkout".to_string()]
        );
        assert_eq!(parse_funnel_steps("a,b,c,d,e,f,g,h").unwrap().len(), 8);
        // Above the upper bound.
        assert!(parse_funnel_steps("a,b,c,d,e,f,g,h,i").is_none());
    }

    #[test]
    fn to_log_record_lifts_log_content() {
        use s10_core::store::EnvelopeRow;
        let row = EnvelopeRow {
            tenant_id: "rust-blog".into(),
            signal_id: "01HLOG".into(),
            kind: "log".into(),
            ingested_at_ms: 1_700_000_000_000,
            envelope: r#"{
                "occurred_at":"2025-01-01T00:00:00Z",
                "name":"disk full",
                "severity":"error",
                "category":"system",
                "body":{"path":"/tmp"},
                "log":{"stack":"at main","structured_body":{"errno":28}},
                "attributes":{"host":"box"}
            }"#
            .into(),
        };
        let rec = super::to_log_record(&row);
        assert_eq!(rec["message"], "disk full");
        assert_eq!(rec["severity"], "error");
        assert_eq!(rec["stack"], "at main");
        assert_eq!(rec["structured_body"]["errno"], 28);
        assert_eq!(rec["body"]["path"], "/tmp");
        assert_eq!(rec["attributes"]["host"], "box");
        // occurred_at wins over ingested_at when present and parseable.
        assert_eq!(rec["occurred_at_ms"], 1_735_689_600_000_i64);
    }

    #[test]
    fn to_log_record_falls_back_to_ingested_at() {
        use s10_core::store::EnvelopeRow;
        let row = EnvelopeRow {
            tenant_id: "rust-blog".into(),
            signal_id: "01HLOG2".into(),
            kind: "log".into(),
            ingested_at_ms: 1_700_000_000_000,
            envelope: r#"{"name":"no timestamp"}"#.into(),
        };
        let rec = super::to_log_record(&row);
        assert_eq!(rec["occurred_at_ms"], 1_700_000_000_000_i64);
        // Absent fields are explicit nulls, not missing keys.
        assert!(rec["stack"].is_null());
        assert!(rec["body"].is_null());
    }

    #[test]
    fn node_start_key_prefers_span_start_time() {
        use super::node_start_key;
        use serde_json::json;
        // start_time present → used.
        assert_eq!(
            node_start_key(&json!({ "start_time": 500, "ingested_at_ms": 999 })),
            500
        );
        // start_time null → fall back to ingested_at_ms.
        assert_eq!(
            node_start_key(&json!({ "start_time": null, "ingested_at_ms": 999 })),
            999
        );
        // neither → 0.
        assert_eq!(node_start_key(&json!({})), 0);
    }

    #[test]
    fn pivot_by_kind_buckets_and_counts() {
        use super::pivot_by_kind;
        use serde_json::json;
        let items = vec![
            json!({ "kind": "event", "signal_id": "a" }),
            json!({ "kind": "bug", "signal_id": "b" }),
            json!({ "kind": "event", "signal_id": "c" }),
        ];
        let pivot = pivot_by_kind(&items);
        assert_eq!(pivot["summary"]["total"], 3);
        assert_eq!(pivot["summary"]["kind_breakdown"]["event"], 2);
        assert_eq!(pivot["summary"]["kind_breakdown"]["bug"], 1);
        assert_eq!(pivot["by_kind"]["event"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn scope_query_forbids_viewer_attribute_filters() {
        // The key auth rule for correlate: a Viewer correlating on an
        // identity/trace attribute is rejected before any query runs.
        use super::scope_query;
        use s10_core::auth::{Principal, Role};
        use s10_core::store::EnvelopeQuery;
        let viewer = Principal {
            role: Role::Viewer,
            tenant: Some("rust-blog".to_string()),
            subject: Some("u1".to_string()),
        };
        let mut q = EnvelopeQuery {
            attribute_filters: vec![("identity.distinct_id".to_string(), "u2".to_string())],
            ..Default::default()
        };
        let res = scope_query(&viewer, &mut q);
        assert!(
            res.is_err(),
            "viewer must be forbidden from attribute filters"
        );
        let (status, _) = res.unwrap_err();
        assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    }

    #[test]
    fn scope_query_pins_tenant_admin_to_own_tenant() {
        use super::scope_query;
        use s10_core::auth::{Principal, Role};
        use s10_core::store::EnvelopeQuery;
        let admin = Principal {
            role: Role::TenantAdmin,
            tenant: Some("rust-blog".to_string()),
            subject: None,
        };
        // Requesting a different tenant → 403.
        let mut cross = EnvelopeQuery {
            tenant_id: Some("other".to_string()),
            ..Default::default()
        };
        assert!(scope_query(&admin, &mut cross).is_err());
        // No tenant requested → pinned to own.
        let mut own = EnvelopeQuery::default();
        assert!(scope_query(&admin, &mut own).is_ok());
        assert_eq!(own.tenant_id.as_deref(), Some("rust-blog"));
    }

    #[test]
    fn pin_single_tenant_scopes_by_role() {
        use super::pin_single_tenant;
        use s10_core::auth::{Principal, Role};
        let operator = Principal {
            role: Role::Operator,
            tenant: None,
            subject: None,
        };
        let admin = Principal {
            role: Role::TenantAdmin,
            tenant: Some("rust-blog".to_string()),
            subject: None,
        };

        // Operator must pin a tenant.
        assert_eq!(
            pin_single_tenant(&operator, Some("rust-blog")).unwrap(),
            "rust-blog"
        );
        let (status, _) = pin_single_tenant(&operator, None).unwrap_err();
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);

        // Scoped role: own tenant ok, no pin → own, cross-tenant → 403.
        assert_eq!(pin_single_tenant(&admin, None).unwrap(), "rust-blog");
        assert_eq!(
            pin_single_tenant(&admin, Some("rust-blog")).unwrap(),
            "rust-blog"
        );
        let (status, _) = pin_single_tenant(&admin, Some("other")).unwrap_err();
        assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    }
}
