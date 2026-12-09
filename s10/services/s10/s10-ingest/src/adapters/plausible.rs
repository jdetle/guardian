//! Plausible Analytics Stats API adapter (pull transport).
//!
//! Plausible only gives out totals, never per-user events, so each
//! timeseries row becomes one `kind=metric` envelope.
//!
//! Stats API v1 timeseries response shape:
//! ```json
//! {"results":[{"date":"2026-05-01","visitors":120,"pageviews":340,
//!              "bounce_rate":45,"visit_duration":90,"visits":150}]}
//! ```
//! The row's `date` becomes `source_event_id`, so pulling the same days again
//! doesn't create duplicates: `(plausible, <date>)` is the dedup key.

use chrono::Utc;
use s10_schema::envelope::{AttrValue, MetricInfo, MetricKind, SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

/// Numeric metric fields lifted from a Stats API row into `measurements`.
const METRIC_FIELDS: &[&str] = &[
    "visitors",
    "pageviews",
    "visits",
    "bounce_rate",
    "visit_duration",
    "events",
];

fn row_to_envelope(
    row: &serde_json::Value,
    site_id: &str,
    tenant_id: &str,
) -> Option<SignalEnvelope> {
    let date = row["date"].as_str()?.to_string();

    let occurred_at = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc())
        .unwrap_or_else(Utc::now);

    let mut measurements = HashMap::new();
    for field in METRIC_FIELDS {
        if let Some(n) = row[*field].as_f64() {
            measurements.insert(format!("plausible.{field}"), n);
        }
    }
    if measurements.is_empty() {
        return None;
    }

    let mut attributes = HashMap::new();
    attributes.insert(
        "plausible.site_id".to_string(),
        AttrValue::Str(site_id.to_string()),
    );
    attributes.insert("plausible.date".to_string(), AttrValue::Str(date.clone()));

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Metric,
        ingested_at: None,
        tenant_id: None,
        source: "plausible".to_string(),
        source_event_id: Some(format!("{site_id}:{date}")),
        received_via: "pull".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some("plausible.stats".to_string()),
        category: None,
        severity: None,
        body: None,
        attributes,
        measurements,
        metric: Some(MetricInfo {
            metric_type: MetricKind::Gauge,
            unit: Some("count".to_string()),
            data_points: vec![],
        }),
        span: None,
        log: None,
        bug: None,
    };
    env.inject_server_fields(tenant_id);
    Some(env)
}

/// Parse a Plausible Stats API v1 timeseries response into envelopes.
pub fn parse_timeseries(json: &str, site_id: &str, tenant_id: &str) -> Vec<SignalEnvelope> {
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    let Some(results) = v["results"].as_array() else {
        return vec![];
    };
    results
        .iter()
        .filter_map(|row| row_to_envelope(row, site_id, tenant_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timeseries_rows() {
        let json = r#"{"results":[
            {"date":"2026-05-01","visitors":120,"pageviews":340,"bounce_rate":45,"visit_duration":90,"visits":150},
            {"date":"2026-05-02","visitors":98,"pageviews":210,"bounce_rate":52,"visit_duration":60,"visits":110}
        ]}"#;
        let envs = parse_timeseries(json, "jdetle.com", "rust-blog");
        assert_eq!(envs.len(), 2);
        assert_eq!(envs[0].source, "plausible");
        assert_eq!(envs[0].received_via, "pull");
        assert_eq!(
            envs[0].source_event_id.as_deref(),
            Some("jdetle.com:2026-05-01")
        );
        assert_eq!(envs[0].kind, SignalKind::Metric);
        assert_eq!(envs[0].measurements.get("plausible.visitors"), Some(&120.0));
    }

    #[test]
    fn empty_or_malformed_yields_nothing() {
        assert!(parse_timeseries("not json", "s", "t").is_empty());
        assert!(parse_timeseries(r#"{"results":[]}"#, "s", "t").is_empty());
    }
}
