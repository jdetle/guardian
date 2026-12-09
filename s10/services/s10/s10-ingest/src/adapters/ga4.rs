//! GA4 BigQuery export adapter.
//! Reads GA4 NDJSON format and maps to SignalEnvelopes.

use chrono::{TimeZone, Utc};
use s10_schema::envelope::{AttrValue, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

pub fn parse_line(line: &str, tenant_id: &str) -> Option<SignalEnvelope> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;

    let event_name = event["event_name"]
        .as_str()
        .unwrap_or("ga4.unknown")
        .to_string();

    // GA4 event_timestamp is in microseconds
    let occurred_at = event["event_timestamp"]
        .as_i64()
        .and_then(|ts_us| Utc.timestamp_micros(ts_us).single())
        .unwrap_or_else(Utc::now);

    let kind = match event_name.as_str() {
        "page_view" | "screen_view" => SignalKind::Page,
        "session_start" | "first_visit" => SignalKind::Event,
        _ => SignalKind::Event,
    };

    let user_id = event["user_id"].as_str().map(String::from);
    let user_pseudo_id = event["user_pseudo_id"].as_str().map(String::from);

    let mut attributes: HashMap<String, AttrValue> = HashMap::new();
    attributes.insert(
        "ga4.stream_id".to_string(),
        AttrValue::Str(event["stream_id"].as_str().unwrap_or("").to_string()),
    );
    attributes.insert(
        "ga4.platform".to_string(),
        AttrValue::Str(event["platform"].as_str().unwrap_or("WEB").to_string()),
    );

    // Extract event params
    if let Some(params) = event["event_params"].as_array() {
        for param in params.iter().take(32) {
            if let Some(key) = param["key"].as_str() {
                let value = param["value"]["string_value"]
                    .as_str()
                    .map(|s| AttrValue::Str(s.to_string()))
                    .or_else(|| param["value"]["int_value"].as_i64().map(AttrValue::Int))
                    .or_else(|| param["value"]["float_value"].as_f64().map(AttrValue::Float));
                if let Some(v) = value {
                    attributes.insert(format!("ga4.{}", key), v);
                }
            }
        }
    }

    let mut measurements = HashMap::new();
    // Extract ecommerce value if present
    if let Some(val) = event["ecommerce"]["purchase_revenue_in_usd"]
        .as_f64()
        .or_else(|| event["ecommerce"]["shipping_value_in_usd"].as_f64())
    {
        measurements.insert("ga4.revenue_usd".to_string(), val);
    }

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind,
        ingested_at: None,
        tenant_id: None,
        source: "ga4".to_string(),
        source_event_id: None,
        received_via: "blob_export".to_string(),
        consent: None,
        resource: None,
        identity: Some(SignalIdentity {
            distinct_id: user_id,
            anonymous_id: user_pseudo_id,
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
        measurements,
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
