use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::{body::Bytes, Json};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::Utc;
use serde_json::json;

use s10_core::auth::{authenticate_tenant_key, bearer_token, tenant_for_key};
use s10_core::raw_row::{RawEnvelopeRejectionRow, RawEnvelopeRow};
use s10_schema::envelope::{BugInfo, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;

use crate::AppState;

// ── Health / readiness ────────────────────────────────────────────────────────

pub async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    let blob_status = match state.wal.ping().await {
        Ok(_) => "ok",
        Err(_) => "error",
    };
    let db_status = match state.store.ping().await {
        Ok(_) => "ok",
        Err(_) => "error",
    };
    Json(json!({ "blob": blob_status, "db": db_status }))
}

pub async fn ready(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let blob_ok = state.wal.ping().await.is_ok();
    let db_status = match state.store.ping().await {
        Ok(_) => "ok",
        Err(e) => {
            tracing::warn!(error = %e, "Postgres unavailable");
            "error"
        }
    };
    if blob_ok && db_status == "ok" {
        (
            StatusCode::OK,
            Json(json!({ "wal": "ok", "db": db_status })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "wal": if blob_ok { "ok" } else { "error" }, "db": db_status })),
        )
    }
}

// ── v2 envelope endpoint ──────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct RejectedItem {
    index: usize,
    reason: String,
}

#[derive(serde::Serialize)]
pub struct IngestResponse {
    accepted: usize,
    pub(crate) rejected: Vec<RejectedItem>,
}

pub async fn upload_envelopes(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<(StatusCode, Json<IngestResponse>), (StatusCode, String)> {
    // Chunked uploads can exceed the wire limit inside the decompression
    // layer. Axum classifies deeply wrapped limit errors as generic 400s.
    let body = body.map_err(|rejection| {
        let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&rejection);
        while let Some(err) = cause {
            if err.is::<http_body_util::LengthLimitError>() {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "payload too large".to_owned(),
                );
            }
            cause = err.source();
        }
        (rejection.status(), rejection.body_text())
    })?;
    envelopes_v2(State(state), headers, body).await
}

pub async fn envelopes_v2(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<IngestResponse>), (StatusCode, String)> {
    let tenant_id = match authenticate_tenant_key(&headers, &state.config.ingest_keys) {
        Some(t) => t.to_string(),
        None => {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing ingest key".into(),
            ))
        }
    };

    let text = std::str::from_utf8(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("body not UTF-8: {e}")))?;

    let mut accepted = 0usize;
    let mut rejected: Vec<RejectedItem> = Vec::new();

    for (idx, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let mut env: SignalEnvelope = match serde_json::from_str(line) {
            Ok(e) => e,
            Err(e) => {
                rejected.push(RejectedItem {
                    index: idx,
                    reason: format!("parse error: {e}"),
                });
                continue;
            }
        };

        env.inject_server_fields(&tenant_id);

        // If the user has said no to the consent this source needs, drop the
        // envelope before it reaches the WAL.
        if !s10_schema::consent::allows(&env) {
            rejected.push(RejectedItem {
                index: idx,
                reason: format!("consent withheld for source '{}'", env.source),
            });
            continue;
        }

        let scrub_hits = s10_core::scrub::scrub_envelope(&mut env);
        // Post-scrub so redacted text yields stable issue groups.
        s10_core::fingerprint::ensure_fingerprint(&mut env);
        if !scrub_hits.is_empty() {
            let store = state.store.clone();
            let kind_str = format!("{:?}", env.kind).to_lowercase();
            let signal_id = env.signal_id.to_string();
            let tenant = tenant_id.clone();
            let now_ms = Utc::now().timestamp_millis();
            let rows: Vec<_> = scrub_hits
                .into_iter()
                .map(|(label, hits)| s10_core::raw_row::ScrubEventRow {
                    tenant_id: tenant.clone(),
                    occurred_at_ms: now_ms,
                    signal_id: signal_id.clone(),
                    kind: kind_str.clone(),
                    rule_label: label,
                    hits,
                })
                .collect();
            tokio::spawn(async move {
                if let Err(e) = store.insert_scrub_events(&rows).await {
                    tracing::warn!(error=%e, "scrub-event insert failed (best-effort)");
                }
            });
        }

        // Too many distinct values: reject outright. Nothing goes to the WAL
        // or to raw_envelopes.
        if let Some(name) = env.name.as_deref() {
            let attr_keys: Vec<&str> = env.attributes.keys().map(|s| s.as_str()).collect();
            if let Err(rej) = state.cardinality.check_and_record(
                &tenant_id,
                &format!("{:?}", env.kind).to_lowercase(),
                name,
                &attr_keys,
            ) {
                tracing::warn!(tenant=%tenant_id, error=%rej.message, "cardinality cap exceeded");

                let store = state.store.clone();
                let row = RawEnvelopeRejectionRow {
                    tenant_id: tenant_id.clone(),
                    kind: format!("{:?}", env.kind).to_lowercase(),
                    name: name.to_string(),
                    reason: "cardinality_exceeded".to_string(),
                    signal_id: env.signal_id.to_string(),
                    distinct_combos: rej.distinct_combos as u64,
                    attribute_keys_sorted: rej.attribute_keys_sorted,
                    rejected_at_ms: Utc::now().timestamp_millis(),
                };
                tokio::spawn(async move {
                    if let Err(e) = store.insert_rejection(&row).await {
                        tracing::warn!(error=%e, "rejection insert failed (best-effort)");
                    }
                });

                rejected.push(RejectedItem {
                    index: idx,
                    reason: rej.message,
                });
                continue;
            }
        }

        // The WAL is the source of truth, so this write must succeed.
        let env_json = serde_json::to_string(&env)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if let Err(e) = state.wal.append(&tenant_id, env_json.as_bytes()).await {
            tracing::error!(tenant = %tenant_id, error = %e, "WAL write failed");
            return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("WAL error: {e}")));
        }

        // The Postgres write is best effort. The WAL already has the data.
        let row = RawEnvelopeRow::from_envelope(&tenant_id, &env, env_json);
        if let Err(e) = state.store.insert_raw(&row).await {
            tracing::warn!(tenant = %tenant_id, error = %e, "store write failed (WAL preserved)");
        }

        accepted += 1;
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(IngestResponse { accepted, rejected }),
    ))
}

// ── v1 legacy adapters ────────────────────────────────────────────────────────

pub async fn track(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(batch): Json<s10_core::event::EventBatch>,
) -> Result<StatusCode, (StatusCode, String)> {
    let tenant_id = match authenticate_tenant_key(&headers, &state.config.ingest_keys) {
        Some(t) => t.to_string(),
        None => {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing ingest key".into(),
            ))
        }
    };

    for event in batch.events {
        let mut env = SignalEnvelope {
            schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
            signal_id: Ulid::generate(),
            occurred_at: event.timestamp,
            kind: SignalKind::Event,
            ingested_at: None,
            tenant_id: None,
            source: "own".to_string(),
            source_event_id: None,
            received_via: "sdk".to_string(),
            consent: None,
            resource: None,
            identity: Some(SignalIdentity {
                distinct_id: event.distinct_id.clone(),
                anonymous_id: event.anonymous_id.clone(),
                session_id: event.session_id.clone(),
                project_id: event.project_id.clone(),
            }),
            context: None,
            trace_context: None,
            name: Some(event.event_name.clone()),
            category: None,
            severity: None,
            body: None,
            attributes: std::collections::HashMap::new(),
            measurements: std::collections::HashMap::new(),
            metric: None,
            span: None,
            log: None,
            bug: None,
        };
        env.inject_server_fields(&tenant_id);

        let env_json = serde_json::to_string(&env)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if let Err(e) = state.wal.append(&tenant_id, env_json.as_bytes()).await {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("WAL error: {e}")));
        }

        let row = RawEnvelopeRow::from_envelope(&tenant_id, &env, env_json);
        if let Err(e) = state.store.insert_raw(&row).await {
            tracing::warn!(error = %e, "store write failed (WAL preserved)");
        }
    }

    Ok(StatusCode::ACCEPTED)
}

pub async fn identify(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<s10_core::identity::IdentifyPayload>,
) -> Result<StatusCode, (StatusCode, String)> {
    let tenant_id = match authenticate_tenant_key(&headers, &state.config.ingest_keys) {
        Some(t) => t.to_string(),
        None => {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing ingest key".into(),
            ))
        }
    };

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at: Utc::now(),
        kind: SignalKind::Identify,
        ingested_at: None,
        tenant_id: None,
        source: "own".to_string(),
        source_event_id: None,
        received_via: "sdk".to_string(),
        consent: None,
        resource: None,
        identity: Some(SignalIdentity {
            distinct_id: Some(payload.distinct_id.clone()),
            anonymous_id: Some(payload.anonymous_id.clone()),
            session_id: None,
            project_id: payload.project_id.clone(),
        }),
        context: None,
        trace_context: None,
        name: None,
        category: None,
        severity: None,
        body: None,
        attributes: std::collections::HashMap::new(),
        measurements: std::collections::HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug: None,
    };
    env.inject_server_fields(&tenant_id);

    let env_json = serde_json::to_string(&env)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Err(e) = state.wal.append(&tenant_id, env_json.as_bytes()).await {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("WAL error: {e}")));
    }

    let row = RawEnvelopeRow::from_envelope(&tenant_id, &env, env_json);
    if let Err(e) = state.store.insert_raw(&row).await {
        tracing::warn!(error = %e, "store write failed (WAL preserved)");
    }

    Ok(StatusCode::OK)
}

pub async fn bug_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(report): Json<s10_core::bug::BugReport>,
) -> Result<StatusCode, (StatusCode, String)> {
    let tenant_id = match authenticate_tenant_key(&headers, &state.config.ingest_keys) {
        Some(t) => t.to_string(),
        None => {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing ingest key".into(),
            ))
        }
    };

    if report.title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "title is required".into()));
    }

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at: Utc::now(),
        kind: SignalKind::Bug,
        ingested_at: None,
        tenant_id: None,
        source: "own".to_string(),
        source_event_id: None,
        received_via: "sdk".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some(report.title.clone()),
        category: None,
        severity: report.severity.clone(),
        body: report
            .description
            .as_ref()
            .map(|d| serde_json::Value::String(d.clone())),
        attributes: std::collections::HashMap::new(),
        measurements: std::collections::HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug: Some(BugInfo {
            fingerprint: None,
            stack: report
                .context
                .as_ref()
                .and_then(|c| c.get("stack"))
                .and_then(|s| s.as_str())
                .map(String::from),
            frames: vec![],
            breadcrumbs: vec![],
            release: None,
        }),
    };
    env.inject_server_fields(&tenant_id);

    let env_json = serde_json::to_string(&env)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Err(e) = state.wal.append(&tenant_id, env_json.as_bytes()).await {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("WAL error: {e}")));
    }

    let row = RawEnvelopeRow::from_envelope(&tenant_id, &env, env_json);
    if let Err(e) = state.store.insert_raw(&row).await {
        tracing::warn!(error = %e, "store write failed (WAL preserved)");
    }

    Ok(StatusCode::ACCEPTED)
}

// ── Sentry DSN compat ─────────────────────────────────────────────────────────

pub async fn sentry_envelope(
    State(state): State<AppState>,
    axum::extract::Path(_project_id): axum::extract::Path<String>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    // Browser SDKs send the key as `?sentry_key=`; server SDKs send it in
    // `X-Sentry-Auth: Sentry sentry_key=…`. Either way it's one of our ingest keys.
    let key = params.get("sentry_key").map(String::as_str).or_else(|| {
        headers
            .get("x-sentry-auth")
            .and_then(|v| v.to_str().ok())
            .and_then(crate::adapters::sentry::sentry_key_from_auth_header)
    });
    let tenant_id = match key.and_then(|key| tenant_for_key(key, &state.config.ingest_keys)) {
        Some(t) => t.to_string(),
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({"error": "unauthorized"})),
            )
        }
    };

    let (envelopes, _skipped) = crate::adapters::sentry::parse_sentry_envelope(&body, &tenant_id);

    let mut accepted = 0usize;
    for mut env in envelopes {
        let scrub_hits = s10_core::scrub::scrub_envelope(&mut env);
        // Post-scrub so redacted text yields stable issue groups.
        s10_core::fingerprint::ensure_fingerprint(&mut env);
        if !scrub_hits.is_empty() {
            let store = state.store.clone();
            let kind_str = format!("{:?}", env.kind).to_lowercase();
            let signal_id = env.signal_id.to_string();
            let tenant = tenant_id.clone();
            let now_ms = Utc::now().timestamp_millis();
            let rows: Vec<_> = scrub_hits
                .into_iter()
                .map(|(label, hits)| s10_core::raw_row::ScrubEventRow {
                    tenant_id: tenant.clone(),
                    occurred_at_ms: now_ms,
                    signal_id: signal_id.clone(),
                    kind: kind_str.clone(),
                    rule_label: label,
                    hits,
                })
                .collect();
            tokio::spawn(async move {
                if let Err(e) = store.insert_scrub_events(&rows).await {
                    tracing::warn!(error=%e, "scrub-event insert failed (best-effort)");
                }
            });
        }
        let env_json = match serde_json::to_string(&env) {
            Ok(j) => j,
            Err(e) => {
                tracing::error!(error = %e, "Sentry envelope serialization failed");
                continue;
            }
        };
        if let Err(e) = state.wal.append(&tenant_id, env_json.as_bytes()).await {
            // Fail the request so the SDK retries; a 200 here loses the event.
            tracing::error!(error = %e, "WAL write failed for Sentry event");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "error": "wal", "accepted": accepted })),
            );
        }
        let row = RawEnvelopeRow::from_envelope(&tenant_id, &env, env_json);
        if let Err(e) = state.store.insert_raw(&row).await {
            tracing::warn!(error = %e, "store write failed for Sentry event (WAL preserved)");
        }
        accepted += 1;
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({ "id": Ulid::generate().to_string(), "accepted": accepted })),
    )
}

/// Keep one OTLP export exactly as it arrived, under the ID the caller chose.
/// Nothing is scrubbed: a trace can hold prompt text.
pub(crate) async fn keep_otlp(
    state: &AppState,
    tenant_id: &str,
    signal_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<(), &'static str> {
    let ct = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/x-protobuf");
    let env_json = serde_json::to_string(&json!({
        "content_type": ct,
        "payload_b64": STANDARD.encode(body),
        "byte_len": body.len(),
    }))
    .map_err(|e| {
        tracing::error!(error = %e, "OTLP envelope JSON failed");
        "serialize"
    })?;
    // One WAL segment per tenant. Keying by signal_id opened a new file for
    // every request and never closed it, so the process ran out of file
    // handles. The protobuf goes in base64 inside a JSON line so the file
    // can be read back; raw bytes split on `\n` couldn't be.
    let wal_line = json!({ "signal_id": signal_id, "otlp": &env_json }).to_string();
    let wal_key = format!("otlp/{tenant_id}");
    if let Err(e) = state.wal.append(&wal_key, wal_line.as_bytes()).await {
        tracing::error!(error = %e, "WAL write failed for OTLP");
        return Err("wal");
    }
    let row = RawEnvelopeRow {
        tenant_id: tenant_id.to_string(),
        ingested_at_ms: Utc::now().timestamp_millis(),
        signal_id: signal_id.to_string(),
        kind: "otlp".to_string(),
        envelope: env_json,
        source: "own".to_string(),
        source_event_id: String::new(),
        received_via: "sdk".to_string(),
    };
    if let Err(e) = state.store.insert_raw(&row).await {
        tracing::warn!(error = %e, "store write failed for OTLP (WAL preserved)");
    }
    tracing::info!(tenant = %tenant_id, bytes = body.len(), signal_id = %signal_id, "OTLP ingest stored");
    Ok(())
}

pub async fn otlp_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(tenant_id) = authenticate_tenant_key(&headers, &state.config.ingest_keys) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        );
    };
    let signal_id = Ulid::generate().to_string();
    match keep_otlp(&state, tenant_id, &signal_id, &headers, &body).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({ "accepted": 1, "signal_id": signal_id })),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error })),
        ),
    }
}

pub async fn query_stub() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "not implemented",
            "plan": "https://github.com/jdetle/platform/blob/main/plans/s10-ingest-contract-sdk.md"
        })),
    )
}

// ── Webhook source receiver ───────────────────────────────────────────────────

/// Webhook receiver for all vendors: POST /v2/sources/{source}/webhook
/// Saves the raw body to the WAL and replies right away, then runs the
/// vendor adapter in the background.
pub async fn source_webhook(
    State(state): State<AppState>,
    axum::extract::Path(source): axum::extract::Path<String>,
    axum::extract::Query(_params): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    // Webhooks authenticate with `Authorization: Bearer <key>`, or with an
    // `X-S10-Key: <key>` header for vendors that can't set Authorization.
    let keys = &state.config.ingest_keys;
    let x_s10_key = headers
        .get("x-s10-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let Some(tenant_id) = bearer_token(&headers)
        .and_then(|t| tenant_for_key(t, keys))
        .or_else(|| x_s10_key.and_then(|t| tenant_for_key(t, keys)))
        .map(str::to_string)
    else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "unauthorized"})),
        );
    };

    // Only known vendors get through. `source` comes from the URL and ends up
    // in a WAL file path, so an unchecked value like `..%2F..` could write
    // outside the WAL directory.
    if crate::adapters::lookup(&source).is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "unknown_source", "source": source})),
        );
    }

    let sig = headers
        .get("x-webhook-signature")
        .or_else(|| headers.get("stripe-signature"))
        .or_else(|| headers.get("x-hub-signature-256"))
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    // Save the raw body to the WAL under `sources/` so we can reply fast.
    let wal_key = format!("sources/{}/{}", source, tenant_id);
    if let Err(e) = state.wal.append(&wal_key, &body).await {
        tracing::error!(error=%e, source=%source, "WAL write failed for webhook body");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "wal error"})),
        );
    }

    // Process it in the background.
    let state_clone = state.clone();
    let body_clone = body.clone();
    let tenant_clone = tenant_id.clone();
    let source_clone = source.clone();
    tokio::spawn(async move {
        crate::adapters::dispatch_webhook(
            &source_clone,
            &body_clone,
            sig.as_deref(),
            &tenant_clone,
            &state_clone,
        )
        .await;
    });

    (StatusCode::ACCEPTED, Json(json!({"status": "accepted"})))
}
