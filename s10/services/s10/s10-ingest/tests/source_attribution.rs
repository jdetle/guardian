//! The source fields sent to /v2/envelopes end up in the RawEnvelopeRow
//! columns used by the (source, source_event_id) dedup index.

use s10_ingest::test_support::TestApp;

const KEY: &str = "s10_ingest_test_abc123";

fn envelope_line(source: Option<&str>, source_event_id: Option<&str>) -> String {
    let mut obj = serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": "2026-05-17T12:00:00Z",
        "kind": "event",
        "name": "forwarded_event",
    });
    let m = obj.as_object_mut().unwrap();
    if let Some(s) = source {
        m.insert("source".into(), serde_json::json!(s));
    }
    if let Some(id) = source_event_id {
        m.insert("source_event_id".into(), serde_json::json!(id));
    }
    if source.is_some() {
        m.insert("received_via".into(), serde_json::json!("blob_export"));
    }
    obj.to_string()
}

#[tokio::test]
async fn first_party_envelope_defaults_to_own_sdk() {
    let app = TestApp::spawn().await;
    let resp = app.post_envelopes_v2(KEY, envelope_line(None, None)).await;
    assert_eq!(resp.status, 202, "{}", resp.json());

    let row = app.mock_store().rows().await.pop().expect("a row");
    let (source, source_event_id, received_via) =
        (row.source, row.source_event_id, row.received_via);
    assert_eq!(source, "own");
    assert_eq!(source_event_id, "");
    assert_eq!(received_via, "sdk");
}

#[tokio::test]
async fn consent_withheld_envelope_is_rejected() {
    let app = TestApp::spawn().await;
    let line = serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": "2026-05-17T12:00:00Z",
        "kind": "event",
        "name": "ga4_event",
        "source": "ga4",
        "received_via": "blob_export",
        "consent": { "analytics": false, "marketing": true,
                     "performance": true, "functional": true },
    })
    .to_string();

    let resp = app.post_envelopes_v2(KEY, line).await;
    assert_eq!(resp.status, 202);
    let v = resp.json();
    assert_eq!(
        v["accepted"], 0,
        "consent-withheld envelope must not be accepted"
    );
    assert_eq!(v["rejected"].as_array().unwrap().len(), 1);
    assert_eq!(app.mock_store().write_count().await, 0, "nothing written");
}

#[tokio::test]
async fn forwarded_envelope_carries_source_columns() {
    let app = TestApp::spawn().await;
    let line = envelope_line(Some("posthog"), Some("evt_abc123"));
    let resp = app.post_envelopes_v2(KEY, line).await;
    assert_eq!(resp.status, 202, "{}", resp.json());

    let row = app.mock_store().rows().await.pop().expect("a row");
    let (source, source_event_id, received_via) =
        (row.source, row.source_event_id, row.received_via);
    assert_eq!(source, "posthog");
    assert_eq!(source_event_id, "evt_abc123");
    assert_eq!(received_via, "blob_export");
}
