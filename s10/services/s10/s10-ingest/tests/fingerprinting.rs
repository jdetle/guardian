//! Fingerprinting at ingest. A bug envelope without a fingerprint gets one
//! worked out for it (after scrubbing). A fingerprint the client sent is
//! kept. Other kinds of envelope are left alone.

use s10_ingest::test_support::TestApp;

const KEY: &str = "s10_ingest_test_abc123";

fn bug_line(name: &str, stack: &str, fingerprint: Option<&str>) -> String {
    let mut bug = serde_json::json!({ "stack": stack });
    if let Some(fp) = fingerprint {
        bug["fingerprint"] = serde_json::json!(fp);
    }
    serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": "2026-06-10T12:00:00Z",
        "kind": "bug",
        "name": name,
        "bug": bug,
    })
    .to_string()
}

#[tokio::test]
async fn bug_without_fingerprint_gets_one_and_ids_collapse() {
    let app = TestApp::spawn().await;

    let resp = app
        .post_envelopes_v2(
            KEY,
            bug_line(
                "TypeError: cannot read user 12345",
                "at loadUser (app.js:120:9)\nat main (app.js:30:1)",
                None,
            ),
        )
        .await;
    assert_eq!(resp.status, 202, "{}", resp.json());
    let first = app.mock_store().last_envelope().await.expect("a row");
    let fp1 = first["bug"]["fingerprint"].as_str().unwrap_or("");
    assert_eq!(fp1.len(), 16, "derived fingerprint: {first}");

    // Same crash, different ids/lines → same group.
    let resp = app
        .post_envelopes_v2(
            KEY,
            bug_line(
                "TypeError: cannot read user 99999",
                "at loadUser (app.js:999:1)\nat main (app.js:31:7)",
                None,
            ),
        )
        .await;
    assert_eq!(resp.status, 202);
    let second = app.mock_store().last_envelope().await.expect("a row");
    assert_eq!(second["bug"]["fingerprint"].as_str().unwrap(), fp1);
}

#[tokio::test]
async fn emitter_fingerprint_is_respected_and_events_untouched() {
    let app = TestApp::spawn().await;

    let resp = app
        .post_envelopes_v2(KEY, bug_line("boom", "at a (x.rs:1:1)", Some("my-group")))
        .await;
    assert_eq!(resp.status, 202);
    let env = app.mock_store().last_envelope().await.expect("a row");
    assert_eq!(env["bug"]["fingerprint"], "my-group");

    let event = serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": "2026-06-10T12:00:00Z",
        "kind": "event",
        "name": "checkout",
    })
    .to_string();
    let resp = app.post_envelopes_v2(KEY, event).await;
    assert_eq!(resp.status, 202);
    let env = app.mock_store().last_envelope().await.expect("a row");
    assert!(env.get("bug").is_none() || env["bug"].is_null());
}
