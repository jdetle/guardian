//! Mixpanel Export API adapter.
//! Reads Mixpanel NDJSON export format.

use chrono::{TimeZone, Utc};
use s10_schema::envelope::{AttrValue, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

pub fn parse_line(line: &str, tenant_id: &str) -> Option<SignalEnvelope> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;

    let event_name = event["event"].as_str()?.to_string();
    let props = event["properties"].as_object()?;

    let kind = SignalKind::Event;

    // `.get()`, not `props["…"]`: indexing a JSON *map* panics on a missing
    // key, so one event without a `distinct_id` used to crash the whole pull.
    let occurred_at = props
        .get("time")
        .and_then(|v| v.as_i64())
        .and_then(|ts| Utc.timestamp_opt(ts, 0).single())
        .unwrap_or_else(Utc::now);

    let distinct_id = props
        .get("distinct_id")
        .and_then(|v| v.as_str())
        .map(String::from);

    let mut attributes: HashMap<String, AttrValue> = HashMap::new();
    attributes.insert(
        "mixpanel.source".to_string(),
        AttrValue::Str("mixpanel".to_string()),
    );

    for (k, v) in props.iter().take(32) {
        if !k.starts_with('$') || k == "$browser" || k == "$os" {
            if let Some(s) = v.as_str() {
                attributes.insert(
                    format!("mixpanel.{}", k.trim_start_matches('$')),
                    AttrValue::Str(s.to_string()),
                );
            }
        }
    }

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind,
        ingested_at: None,
        tenant_id: None,
        source: "mixpanel".to_string(),
        // Mixpanel's own dedup id. Exports overlap between runs, so this is
        // what stops the same event being stored twice.
        source_event_id: props
            .get("$insert_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from),
        received_via: "pull".to_string(),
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
        bug: None,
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
