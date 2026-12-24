//! PostHog batch export adapter.
//! Reads PostHog NDJSON export format and maps to SignalEnvelopes.

use chrono::Utc;
use s10_schema::envelope::{AttrValue, BugInfo, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

pub fn parse_line(line: &str, tenant_id: &str) -> Option<SignalEnvelope> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;

    let event_name = event["event"]
        .as_str()
        .unwrap_or("posthog.unknown")
        .to_string();

    let kind = match event_name.as_str() {
        "$pageview" => SignalKind::Page,
        "$pageleave" => SignalKind::Event,
        "$identify" => SignalKind::Identify,
        "$exception" | "$crash" => SignalKind::Bug,
        _ => SignalKind::Event,
    };

    let occurred_at = event["timestamp"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);

    let distinct_id = event["distinct_id"].as_str().map(String::from);

    let mut attributes: HashMap<String, AttrValue> = HashMap::new();
    attributes.insert(
        "posthog.source".to_string(),
        AttrValue::Str("posthog".to_string()),
    );
    if let Some(props) = event["properties"].as_object() {
        for (k, v) in props.iter().take(64) {
            if k.starts_with('$') {
                let clean_key = format!("posthog.{}", k.trim_start_matches('$'));
                if let Some(s) = v.as_str() {
                    attributes.insert(clean_key, AttrValue::Str(s.to_string()));
                } else if let Some(b) = v.as_bool() {
                    attributes.insert(clean_key, AttrValue::Bool(b));
                } else if let Some(n) = v.as_f64() {
                    attributes.insert(clean_key, AttrValue::Float(n));
                }
            }
        }
    }

    let bug = if matches!(kind, SignalKind::Bug) {
        Some(BugInfo {
            fingerprint: event["properties"]["$exception_fingerprint"]
                .as_str()
                .map(String::from),
            stack: event["properties"]["$exception_stack_trace_raw"]
                .as_str()
                .map(String::from),
            frames: vec![],
            breadcrumbs: vec![],
            release: event["properties"]["$lib_version"]
                .as_str()
                .map(String::from),
        })
    } else {
        None
    };

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind,
        ingested_at: None,
        tenant_id: None,
        source: "posthog".to_string(),
        source_event_id: None,
        received_via: "blob_export".to_string(),
        consent: None,
        resource: None,
        identity: Some(SignalIdentity {
            distinct_id,
            anonymous_id: None,
            session_id: None,
            project_id: None,
        }),
        context: None,
        trace_context: None,
        name: Some(event_name),
        category: None,
        severity: None,
        body: None,
        attributes,
        measurements: HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug,
    };
    env.inject_server_fields(tenant_id);
    Some(env)
}

pub fn parse_ndjson(ndjson: &str, tenant_id: &str) -> Vec<SignalEnvelope> {
    ndjson
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| parse_line(l, tenant_id))
        .collect()
}
