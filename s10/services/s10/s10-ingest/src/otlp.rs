//! Keep each OTLP/HTTP trace export whole, then convert it to native,
//! queryable spans. The spans deliberately omit free-form attributes, events,
//! links and status messages. The whole export keeps them, unscrubbed.
use crate::AppState;
use axum::{
    body::Bytes,
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use opentelemetry_proto::tonic::{
    collector::trace::v1::{
        ExportTracePartialSuccess, ExportTraceServiceRequest, ExportTraceServiceResponse,
    },
    common::v1::any_value::Value::StringValue,
    trace::v1::Span,
};
use prost::Message;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn valid_id(id: &[u8], len: usize) -> bool {
    id.len() == len && id.iter().any(|b| *b != 0)
}

/// The same export always gets the same ID, so a client that retries does not
/// store it twice.
fn export_id(tenant: &str, body: &[u8]) -> String {
    let hash = Sha256::new()
        .chain_update("otlp-export")
        .chain_update(tenant)
        .chain_update([0])
        .chain_update(body)
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    s10_schema::ulid::Ulid::from_bytes(bytes).to_string()
}

fn project(span: Span, resource: &Value, tenant: &str) -> Option<Value> {
    let parent = &span.parent_span_id;
    if !valid_id(&span.trace_id, 16)
        || !valid_id(&span.span_id, 8)
        || (!parent.is_empty() && (!valid_id(parent, 8) || parent == &span.span_id))
        || span.start_time_unix_nano == 0
        || span.end_time_unix_nano < span.start_time_unix_nano
        || span.name.trim().is_empty()
        || span.name.len() > 512
    {
        return None;
    }
    let start = (span.start_time_unix_nano / 1_000_000) as i64;
    let end = span.end_time_unix_nano / 1_000_000;
    // Stable primary key for retries, scoped even when two tenants share external IDs.
    let hash = Sha256::new()
        .chain_update(tenant)
        .chain_update(&span.trace_id)
        .chain_update(&span.span_id)
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    let id = s10_schema::ulid::Ulid::from_bytes(bytes);
    let kind = match span.kind {
        1 => Some("internal"),
        2 => Some("server"),
        3 => Some("client"),
        4 => Some("producer"),
        5 => Some("consumer"),
        _ => None,
    };
    let status = match span.status.map(|s| s.code) {
        Some(1) => "ok",
        Some(2) => "error",
        _ => "unset",
    };
    Some(json!({
        "signal_id":id,"kind":"span","source":"otlp","received_via":"otlp",
        "occurred_at":chrono::DateTime::from_timestamp_millis(start)?,
        "name":s10_core::scrub::scrub(&span.name),"resource":resource,
        "trace_context":{"trace_id":hex::encode(span.trace_id),"span_id":hex::encode(span.span_id),
          "parent_span_id":(!parent.is_empty()).then(||hex::encode(parent))},
        "span":{"start_time":start,"end_time":end,"kind":kind,"status":status}
    }))
}

pub async fn traces(state: State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(tenant) = s10_core::auth::authenticate_tenant_key(&headers, &state.config.ingest_keys)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    // Before decoding, so an export we cannot read is still kept.
    let id = export_id(tenant, &body);
    if let Err(error) = crate::handlers::keep_otlp(&state, tenant, &id, &headers, &body).await {
        // OTLP clients retry a 503 but give up on a 500.
        return (StatusCode::SERVICE_UNAVAILABLE, error).into_response();
    }
    let mime = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("")
        .trim();
    let binary = mime == "application/x-protobuf";
    let decoded = match mime {
        "application/x-protobuf" => ExportTraceServiceRequest::decode(body).ok(),
        "application/json" => serde_json::from_slice(&body).ok(),
        _ => {
            return (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Use application/json or application/x-protobuf",
            )
                .into_response()
        }
    };
    let Some(request) = decoded else {
        return (StatusCode::BAD_REQUEST, "Invalid OTLP trace export").into_response();
    };
    let mut lines = Vec::new();
    let mut rejected = 0;
    let mut count = 0;
    for group in request.resource_spans {
        let mut resource = json!({});
        for attr in group.resource.into_iter().flat_map(|r| r.attributes) {
            let field = match attr.key.as_str() {
                "service.name" => "service_name",
                "service.version" => "service_version",
                "deployment.environment" | "deployment.environment.name" => "environment",
                _ => continue,
            };
            if let Some(StringValue(value)) = attr.value.and_then(|v| v.value) {
                if value.len() <= 256 {
                    resource[field] = json!(s10_core::scrub::scrub(&value));
                }
            }
        }
        for span in group.scope_spans.into_iter().flat_map(|s| s.spans) {
            count += 1;
            if count > 4096 {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Split exports into at most 4096 spans",
                )
                    .into_response();
            }
            if let Some(value) = project(span, &resource, tenant) {
                serde_json::to_writer(&mut lines, &value).expect("JSON value to Vec");
                lines.push(b'\n');
            } else {
                rejected += 1;
            }
        }
    }
    if !lines.is_empty() {
        match crate::handlers::envelopes_v2(state, headers, lines.into()).await {
            Ok((_, Json(result))) => rejected += result.rejected.len() as i64,
            Err((status, _)) => return (status, "Span storage failed").into_response(),
        }
    }
    let message = "Invalid span ID, name, time range or envelope";
    if binary {
        let response = ExportTraceServiceResponse {
            partial_success: (rejected > 0).then(|| ExportTracePartialSuccess {
                rejected_spans: rejected,
                error_message: message.into(),
            }),
        };
        (
            [(header::CONTENT_TYPE, "application/x-protobuf")],
            response.encode_to_vec(),
        )
            .into_response()
    } else if rejected > 0 {
        Json(
            json!({"partialSuccess":{"rejectedSpans":rejected.to_string(),"errorMessage":message}}),
        )
        .into_response()
    } else {
        Json(json!({})).into_response()
    }
}

#[test]
fn stable_signal_ids_are_isolated_by_tenant() {
    let fixture = include_str!("../tests/trace.json");
    let request: ExportTraceServiceRequest = serde_json::from_str(fixture).unwrap();
    let span = &request.resource_spans[0].scope_spans[0].spans[0];
    let id = |tenant| project(span.clone(), &json!({}), tenant).unwrap()["signal_id"].clone();
    assert_eq!(id("a"), id("a"));
    assert_ne!(id("a"), id("b"));
}
