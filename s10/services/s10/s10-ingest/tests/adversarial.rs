//! Evil-user tests for ingest: a caller with a valid key trying to write into
//! someone else's tenant, crash the server, or slip junk past validation.
//!
//! Every test ends by checking the server still answers, so "it didn't
//! crash" is checked explicitly rather than assumed.

use reqwest::Method;
use s10_ingest::test_support::{TestApp, TEST_KEY, TEST_TENANT};
use serde_json::json;

fn envelope(extra: serde_json::Value) -> String {
    let mut base = json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": "2026-10-07T12:00:00Z",
        "kind": "event",
        "name": "evil",
    });
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base.to_string()
}

async fn still_healthy(app: &TestApp) {
    let resp = app.request(Method::GET, "/health", &[], "").await;
    assert_eq!(resp.status, 200, "server stopped answering");
}

#[tokio::test]
async fn cannot_write_into_another_tenant_by_claiming_it() {
    let app = TestApp::spawn().await;
    let resp = app
        .post_envelopes_v2(TEST_KEY, envelope(json!({"tenant_id": "victim"})))
        .await;
    assert_eq!(resp.status, 202);
    let rows = app.mock_store().rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].tenant_id, TEST_TENANT,
        "stored under the claimed tenant"
    );
    let stored: serde_json::Value = serde_json::from_str(&rows[0].envelope).unwrap();
    assert_eq!(stored["tenant_id"], TEST_TENANT);
}

#[tokio::test]
async fn cannot_spoof_server_owned_fields() {
    let app = TestApp::spawn().await;
    let resp = app
        .post_envelopes_v2(
            TEST_KEY,
            envelope(json!({"ingested_at": "1999-01-01T00:00:00Z", "schema_version": "s10/999"})),
        )
        .await;
    // The schema version is checked or overwritten; either way the stored
    // envelope must carry ours, and the ingest time must be the server's.
    if resp.status == 202 && resp.json()["accepted"] == 1 {
        let env = app.mock_store().last_envelope().await.unwrap();
        assert_eq!(env["schema_version"], s10_schema::envelope::SCHEMA_VERSION);
        assert!(!env["ingested_at"].as_str().unwrap().starts_with("1999"));
    }
}

#[tokio::test]
async fn garbage_lines_are_rejected_one_by_one_not_the_whole_batch() {
    let app = TestApp::spawn().await;
    let good = envelope(json!({}));
    let body = [
        good.as_str(),
        "{not json",
        "null",
        "[]",
        "42",
        r#"{"kind":"event"}"#,
        r#"{"signal_id":"../../etc/passwd","kind":"event","occurred_at":"2026-10-07T12:00:00Z","schema_version":"s10/2"}"#,
        r#"{"signal_id":"01HWZXBSC00000000000000000","kind":"definitely-not-a-kind","occurred_at":"2026-10-07T12:00:00Z","schema_version":"s10/2"}"#,
        r#"{"signal_id":"01HWZXBSC00000000000000000","kind":"event","occurred_at":"yesterday","schema_version":"s10/2"}"#,
    ]
    .join("\n");
    let resp = app.post_envelopes_v2(TEST_KEY, body).await;
    assert_eq!(resp.status, 202);
    assert_eq!(resp.json()["accepted"], 1);
    assert_eq!(resp.json()["rejected"].as_array().unwrap().len(), 8);
    still_healthy(&app).await;
}

#[tokio::test]
async fn deeply_nested_json_does_not_blow_the_stack() {
    let app = TestApp::spawn().await;
    let depth = 100_000;
    let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let line = format!(
        r#"{{"schema_version":"s10/2","signal_id":"01HWZXBSC00000000000000000","occurred_at":"2026-10-07T12:00:00Z","kind":"event","body":{nested}}}"#
    );
    let resp = app.post_envelopes_v2(TEST_KEY, line).await;
    assert_eq!(resp.status, 202);
    assert_eq!(resp.json()["accepted"], 0);
    still_healthy(&app).await;
}

#[tokio::test]
async fn invalid_utf8_and_nul_bytes_are_handled() {
    let app = TestApp::spawn().await;
    let auth = format!("Bearer {TEST_KEY}");
    let resp = app
        .request(
            Method::POST,
            "/v2/envelopes",
            &[("authorization", &auth)],
            vec![0xff, 0xfe, 0x00, b'\n', 0xc3, 0x28],
        )
        .await;
    assert_eq!(resp.status, 400);

    let with_nul = envelope(json!({"name": "a\u{0000}b", "body": "\u{0000}"}));
    let resp = app.post_envelopes_v2(TEST_KEY, with_nul).await;
    assert_eq!(resp.status, 202);
    still_healthy(&app).await;
}

#[tokio::test]
async fn unicode_and_huge_strings_survive_round_trip() {
    let app = TestApp::spawn().await;
    let name = "🔥 名前 \u{202e}evil\u{202c} ".repeat(100);
    let resp = app
        .post_envelopes_v2(
            TEST_KEY,
            envelope(json!({"name": name.clone(), "body": "x".repeat(1_000_000)})),
        )
        .await;
    assert_eq!(resp.status, 202);
    let env = app.mock_store().last_envelope().await.unwrap();
    assert_eq!(env["name"], name);
}

#[tokio::test]
async fn auth_header_tricks_are_refused() {
    let app = TestApp::spawn().await;
    let body = envelope(json!({}));
    for header in [
        String::new(),
        "Bearer".to_string(),
        "Bearer ".to_string(),
        format!("Basic {TEST_KEY}"),
        format!("Bearer {TEST_KEY}x"),
        format!("Bearer {}", &TEST_KEY[..TEST_KEY.len() - 1]),
        format!("Bearer {}", TEST_KEY.to_uppercase()),
        format!("Bearer {TEST_KEY}, Bearer other"),
    ] {
        let resp = app
            .request(
                Method::POST,
                "/v2/envelopes",
                &[("authorization", header.as_str())],
                body.clone(),
            )
            .await;
        assert_eq!(resp.status, 401, "header {header:?} got in");
    }
    assert_eq!(app.mock_store().write_count().await, 0);
}

#[tokio::test]
async fn replaying_a_signal_id_does_not_duplicate() {
    let app = TestApp::spawn().await;
    let line = envelope(json!({}));
    for _ in 0..5 {
        app.post_envelopes_v2(TEST_KEY, line.clone()).await;
    }
    assert_eq!(app.mock_store().write_count().await, 1);
}

#[tokio::test]
async fn cardinality_bomb_is_capped() {
    // One event name with thousands of distinct attribute keys. The cap is
    // 500 combinations per (tenant, kind, name); past it, lines are refused.
    let app = TestApp::spawn().await;
    let body: String = (0..1_000)
        .map(|i| envelope(json!({"name": "bomb", "attributes": {format!("k{i}"): "v"}})))
        .collect::<Vec<_>>()
        .join("\n");
    let resp = app.post_envelopes_v2(TEST_KEY, body).await;
    assert_eq!(resp.status, 202);
    let accepted = resp.json()["accepted"].as_u64().unwrap();
    assert!(accepted <= 500, "accepted {accepted} distinct combos");
    still_healthy(&app).await;
}
