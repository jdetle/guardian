//! Adapter for Lighthouse JSON reports (from the audit worker).
//!
//! Lighthouse writes one JSON report per URL. Each scored category
//! (performance, accessibility, best-practices, seo, pwa) becomes a
//! `kind=metric` envelope named `lighthouse.<category>` with a 0–100 `score`.
//! Lab metrics (LCP, CLS, TBT, …) go together into one more envelope,
//! `lighthouse.lab_metrics`.

use chrono::Utc;
use s10_schema::envelope::{AttrValue, MetricInfo, MetricKind, SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

/// Lab-metric audit ids lifted into `lighthouse.lab_metrics` measurements.
const LAB_METRICS: &[&str] = &[
    "first-contentful-paint",
    "largest-contentful-paint",
    "cumulative-layout-shift",
    "total-blocking-time",
    "speed-index",
    "interactive",
    "max-potential-fid",
];

fn base_envelope(name: &str, url: &str, fetch_time: &str, tenant_id: &str) -> SignalEnvelope {
    let occurred_at = chrono::DateTime::parse_from_rfc3339(fetch_time)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    let mut attributes = HashMap::new();
    attributes.insert("audit.url".to_string(), AttrValue::Str(url.to_string()));
    attributes.insert(
        "audit.tool".to_string(),
        AttrValue::Str("lighthouse".to_string()),
    );

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Metric,
        ingested_at: None,
        tenant_id: None,
        source: "lighthouse".to_string(),
        source_event_id: Some(format!("{url}:{fetch_time}:{name}")),
        received_via: "pull".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some(name.to_string()),
        category: None,
        severity: None,
        body: None,
        attributes,
        measurements: HashMap::new(),
        metric: Some(MetricInfo {
            metric_type: MetricKind::Gauge,
            unit: None,
            data_points: vec![],
        }),
        span: None,
        log: None,
        bug: None,
    };
    env.inject_server_fields(tenant_id);
    env
}

/// Parse a Lighthouse JSON report into category + lab-metric envelopes.
pub fn parse_report(json: &str, audited_url: &str, tenant_id: &str) -> Vec<SignalEnvelope> {
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    let url = v["finalUrl"]
        .as_str()
        .or_else(|| v["requestedUrl"].as_str())
        .unwrap_or(audited_url);
    let fetch_time = v["fetchTime"].as_str().unwrap_or("").to_string();

    let mut envelopes = Vec::new();

    // One metric envelope per scored category.
    if let Some(categories) = v["categories"].as_object() {
        for (cat_id, cat) in categories {
            let Some(score) = cat["score"].as_f64() else {
                continue;
            };
            let mut env =
                base_envelope(&format!("lighthouse.{cat_id}"), url, &fetch_time, tenant_id);
            // Lighthouse scores are 0–1; surface as 0–100.
            env.measurements.insert("score".to_string(), score * 100.0);
            envelopes.push(env);
        }
    }

    // Lab metrics folded into a single envelope.
    if let Some(audits) = v["audits"].as_object() {
        let mut env = base_envelope("lighthouse.lab_metrics", url, &fetch_time, tenant_id);
        for id in LAB_METRICS {
            if let Some(value) = audits.get(*id).and_then(|a| a["numericValue"].as_f64()) {
                env.measurements.insert(id.replace('-', "_"), value);
            }
        }
        if !env.measurements.is_empty() {
            envelopes.push(env);
        }
    }

    envelopes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_categories_and_lab_metrics() {
        let json = r#"{
            "finalUrl": "https://jdetle.com/",
            "fetchTime": "2026-05-17T12:00:00.000Z",
            "categories": {
                "performance": {"score": 0.92},
                "accessibility": {"score": 0.88},
                "seo": {"score": 1.0}
            },
            "audits": {
                "largest-contentful-paint": {"numericValue": 2400.0},
                "cumulative-layout-shift": {"numericValue": 0.05},
                "total-blocking-time": {"numericValue": 120.0}
            }
        }"#;
        let envs = parse_report(json, "https://jdetle.com/", "rust-blog");
        // 3 categories + 1 lab_metrics
        assert_eq!(envs.len(), 4);
        let perf = envs
            .iter()
            .find(|e| e.name.as_deref() == Some("lighthouse.performance"))
            .unwrap();
        assert_eq!(perf.source, "lighthouse");
        assert_eq!(perf.measurements.get("score"), Some(&92.0));
        let lab = envs
            .iter()
            .find(|e| e.name.as_deref() == Some("lighthouse.lab_metrics"))
            .unwrap();
        assert_eq!(
            lab.measurements.get("largest_contentful_paint"),
            Some(&2400.0)
        );
    }

    #[test]
    fn malformed_report_yields_nothing() {
        assert!(parse_report("not json", "u", "t").is_empty());
    }
}
