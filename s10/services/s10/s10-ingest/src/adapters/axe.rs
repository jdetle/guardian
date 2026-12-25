//! Adapter for axe-core accessibility results (from the audit worker).
//!
//! `@axe-core/cli --stdout` prints a JSON array with one result per URL, each
//! with a `violations` array. Every violation becomes a `kind=bug` envelope
//! with `name=axe.<rule-id>` and `severity=<impact>`. The number of affected
//! nodes and the help URL go in attributes.

use chrono::Utc;
use s10_schema::envelope::{AttrValue, BugInfo, SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

fn violation_to_envelope(
    violation: &serde_json::Value,
    url: &str,
    timestamp: &str,
    tenant_id: &str,
) -> Option<SignalEnvelope> {
    let rule_id = violation["id"].as_str()?;
    let impact = violation["impact"].as_str().unwrap_or("minor");
    let help = violation["help"].as_str().unwrap_or("");
    let help_url = violation["helpUrl"].as_str().unwrap_or("");
    let node_count = violation["nodes"].as_array().map(|n| n.len()).unwrap_or(0);

    let occurred_at = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    let mut attributes = HashMap::new();
    attributes.insert("audit.url".to_string(), AttrValue::Str(url.to_string()));
    attributes.insert(
        "audit.tool".to_string(),
        AttrValue::Str("axe-core".to_string()),
    );
    attributes.insert(
        "axe.rule_id".to_string(),
        AttrValue::Str(rule_id.to_string()),
    );
    attributes.insert(
        "axe.help_url".to_string(),
        AttrValue::Str(help_url.to_string()),
    );
    attributes.insert(
        "axe.node_count".to_string(),
        AttrValue::Int(node_count as i64),
    );

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Bug,
        ingested_at: None,
        tenant_id: None,
        source: "axe".to_string(),
        source_event_id: Some(format!("{url}:{rule_id}:{timestamp}")),
        received_via: "pull".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some(format!("axe.{rule_id}")),
        category: None,
        severity: Some(impact.to_string()),
        body: Some(serde_json::Value::String(help.to_string())),
        attributes,
        measurements: HashMap::from([("axe.node_count".to_string(), node_count as f64)]),
        metric: None,
        span: None,
        log: None,
        bug: Some(BugInfo {
            fingerprint: Some(format!("axe:{rule_id}")),
            stack: None,
            frames: vec![],
            breadcrumbs: vec![],
            release: None,
        }),
    };
    env.inject_server_fields(tenant_id);
    Some(env)
}

/// Parse `@axe-core/cli --stdout` JSON (array of per-URL result objects).
pub fn parse_results(json: &str, audited_url: &str, tenant_id: &str) -> Vec<SignalEnvelope> {
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    // Accept either the CLI array form or a single results object.
    let results: Vec<&serde_json::Value> = match &v {
        serde_json::Value::Array(a) => a.iter().collect(),
        obj => vec![obj],
    };

    let mut envelopes = Vec::new();
    for result in results {
        let url = result["url"].as_str().unwrap_or(audited_url);
        let timestamp = result["timestamp"].as_str().unwrap_or("");
        if let Some(violations) = result["violations"].as_array() {
            for violation in violations {
                if let Some(env) = violation_to_envelope(violation, url, timestamp, tenant_id) {
                    envelopes.push(env);
                }
            }
        }
    }
    envelopes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_violations_into_bug_envelopes() {
        let json = r#"[{
            "url": "https://jdetle.com/",
            "timestamp": "2026-05-17T12:00:00.000Z",
            "violations": [
                {"id":"color-contrast","impact":"serious","help":"Elements must have sufficient contrast",
                 "helpUrl":"https://dequeuniversity.com/rules/axe/4.8/color-contrast",
                 "nodes":[{},{}]},
                {"id":"image-alt","impact":"critical","help":"Images must have alt text",
                 "helpUrl":"https://example.com","nodes":[{}]}
            ]
        }]"#;
        let envs = parse_results(json, "https://jdetle.com/", "rust-blog");
        assert_eq!(envs.len(), 2);
        let cc = envs
            .iter()
            .find(|e| e.name.as_deref() == Some("axe.color-contrast"))
            .unwrap();
        assert_eq!(cc.kind, SignalKind::Bug);
        assert_eq!(cc.source, "axe");
        assert_eq!(cc.severity.as_deref(), Some("serious"));
        assert_eq!(cc.measurements.get("axe.node_count"), Some(&2.0));
    }

    #[test]
    fn no_violations_yields_nothing() {
        let json = r#"[{"url":"u","timestamp":"t","violations":[]}]"#;
        assert!(parse_results(json, "u", "t").is_empty());
        assert!(parse_results("garbage", "u", "t").is_empty());
    }
}
