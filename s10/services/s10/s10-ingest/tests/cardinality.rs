use chrono::Utc;
use s10_ingest::test_support::TestApp;
use s10_schema::envelope::{SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;

fn line_for_key(attr_key: &str) -> String {
    let env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at: Utc::now(),
        kind: SignalKind::Event,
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
        name: Some("cardinality_test".to_string()),
        severity: None,
        category: None,
        body: None,
        attributes: std::collections::HashMap::from([(
            attr_key.to_string(),
            s10_schema::envelope::AttrValue::Str("v".to_string()),
        )]),
        measurements: std::collections::HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug: None,
    };
    serde_json::to_string(&env).unwrap()
}

#[tokio::test]
async fn envelopes_v2_rejects_over_cardinality_cap_per_line() {
    let app = TestApp::spawn().await;

    // Stay under cap
    let mut body = String::new();
    for i in 0..500 {
        body.push_str(&line_for_key(&format!("k{i}")));
        body.push('\n');
    }
    let ok = app.post_envelopes_v2("s10_ingest_test_abc123", body).await;
    assert_eq!(ok.status, 202, "{}", ok.json());

    // One more distinct attribute-key combo should be rejected for that series.
    let bad = app
        .post_envelopes_v2("s10_ingest_test_abc123", line_for_key("k500"))
        .await;
    assert_eq!(
        bad.status, 202,
        "ingest returns 202 with per-line rejections"
    );

    let v: serde_json::Value = bad.json();
    assert_eq!(v["accepted"], 0);
    let rejected = v["rejected"].as_array().expect("rejected array");
    assert_eq!(rejected.len(), 1);
    assert!(
        rejected[0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("cardinality cap"),
        "{rejected:?}"
    );
}
