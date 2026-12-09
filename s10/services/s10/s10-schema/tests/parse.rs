//! Phase 0.A — Schema parse / roundtrip acceptance tests (A1–A10)
//!
//! These tests are written BEFORE the s10-schema crate exists.
//! They will fail to compile until Phase 1 (feat/s10-schema) ships the crate.
//! When Phase 1 merges, all tests A1–A7 must pass with `cargo test -p s10-schema`.

// This import will fail until Phase 1 ships.
use s10_schema::{SignalEnvelope, SignalKind};

// ── Fixtures ─────────────────────────────────────────────────────────────────

fn minimal_json() -> serde_json::Value {
    serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": "01HX0000000000000000000000",
        "occurred_at": "2026-04-17T12:00:00Z",
        "kind": "event"
    })
}

fn full_json() -> serde_json::Value {
    serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": "01HX0000000000000000000001",
        "occurred_at": "2026-04-17T12:00:00Z",
        "kind": "event",
        "name": "signup_completed",
        "resource": {
            "service_name": "agentdds-webapp",
            "service_version": "1.0.0",
            "environment": "production",
            "sdk_name": "s10-web",
            "sdk_version": "2.0.0",
            "sdk_language": "typescript"
        },
        "identity": {
            "distinct_id": "user_42",
            "anonymous_id": "anon_abc",
            "session_id": "sess_xyz",
            "project_id": "agentdds"
        },
        "context": {
            "current_url": "https://app.agentdds.com/signup",
            "pathname": "/signup",
            "referrer": "https://google.com",
            "utm_source": "google",
            "utm_medium": "cpc",
            "utm_campaign": "brand"
        },
        "attributes": {
            "plan": "pro",
            "trial": false,
            "seat_count": 5
        },
        "measurements": {
            "lcp_ms": 1200.0,
            "cls": 0.05
        }
    })
}

// ── A1: Valid minimal envelope deserializes without error ─────────────────────

#[test]
fn a1_valid_minimal_envelope_deserializes() {
    let json = minimal_json().to_string();
    let result = serde_json::from_str::<SignalEnvelope>(&json);
    assert!(result.is_ok(), "Expected Ok, got: {:?}", result.err());
    let env = result.unwrap();
    assert_eq!(env.kind, SignalKind::Event);
}

// ── A2: Missing `kind` returns Err referencing "kind" ────────────────────────

#[test]
fn a2_missing_kind_fails() {
    let mut json = minimal_json();
    json.as_object_mut().unwrap().remove("kind");
    let result = serde_json::from_str::<SignalEnvelope>(&json.to_string());
    assert!(result.is_err(), "Expected Err when kind is missing");
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("kind"),
        "Error message should reference 'kind', got: {msg}"
    );
}

// ── A3: Missing `signal_id` returns Err ──────────────────────────────────────

#[test]
fn a3_missing_signal_id_fails() {
    let mut json = minimal_json();
    json.as_object_mut().unwrap().remove("signal_id");
    let result = serde_json::from_str::<SignalEnvelope>(&json.to_string());
    assert!(result.is_err(), "Expected Err when signal_id is missing");
}

// ── A4: Missing `occurred_at` returns Err ────────────────────────────────────

#[test]
fn a4_missing_occurred_at_fails() {
    let mut json = minimal_json();
    json.as_object_mut().unwrap().remove("occurred_at");
    let result = serde_json::from_str::<SignalEnvelope>(&json.to_string());
    assert!(result.is_err(), "Expected Err when occurred_at is missing");
}

// ── A5: All 10 `kind` variants deserialize ───────────────────────────────────

#[test]
fn a5_all_kind_variants_deserialize() {
    let kinds = [
        "event", "identify", "alias", "group", "page", "log", "metric", "span", "bug", "raw",
    ];
    for kind_str in kinds {
        let mut json = minimal_json();
        json["kind"] = serde_json::Value::String(kind_str.to_string());
        let result = serde_json::from_str::<SignalEnvelope>(&json.to_string());
        assert!(
            result.is_ok(),
            "Expected Ok for kind={kind_str}, got: {:?}",
            result.err()
        );
    }
}

// ── A6: Full envelope round-trips (serialize → deserialize → re-serialize) ───

#[test]
fn a6_full_envelope_roundtrips() {
    let json_str = full_json().to_string();
    let env: SignalEnvelope = serde_json::from_str(&json_str).expect("first deserialize");
    let re_serialized = serde_json::to_string(&env).expect("re-serialize");
    let env2: SignalEnvelope = serde_json::from_str(&re_serialized).expect("second deserialize");
    // Key fields must survive the round-trip.
    assert_eq!(env.signal_id, env2.signal_id);
    assert_eq!(env.kind, env2.kind);
    assert_eq!(env.occurred_at, env2.occurred_at);
}

// ── A7: Invalid ULID format is rejected ──────────────────────────────────────

#[test]
fn a7_invalid_signal_id_rejected() {
    let mut json = minimal_json();
    json["signal_id"] = serde_json::Value::String("not-a-ulid!!!".to_string());
    let result = serde_json::from_str::<SignalEnvelope>(&json.to_string());
    assert!(result.is_err(), "Expected Err for invalid ULID, but got Ok");
}

// ── A8: Source attribution defaults when omitted ─────────────────────────────

#[test]
fn a8_source_attribution_defaults() {
    let env: SignalEnvelope =
        serde_json::from_str(&minimal_json().to_string()).expect("deserialize");
    assert_eq!(env.source, "own", "source defaults to own");
    assert_eq!(env.received_via, "sdk", "received_via defaults to sdk");
    assert!(env.source_event_id.is_none());
    assert!(env.consent.is_none());
}

// ── A9: Forwarded envelope round-trips source + consent ──────────────────────

#[test]
fn a9_source_and_consent_roundtrip() {
    let mut json = full_json();
    let obj = json.as_object_mut().unwrap();
    obj.insert("source".into(), serde_json::json!("posthog"));
    obj.insert("source_event_id".into(), serde_json::json!("evt_abc123"));
    obj.insert("received_via".into(), serde_json::json!("blob_export"));
    obj.insert(
        "consent".into(),
        serde_json::json!({ "analytics": true, "marketing": false,
                            "performance": true, "functional": true }),
    );

    let env: SignalEnvelope = serde_json::from_str(&json.to_string()).expect("deserialize");
    let env2: SignalEnvelope =
        serde_json::from_str(&serde_json::to_string(&env).unwrap()).expect("roundtrip");

    assert_eq!(env2.source, "posthog");
    assert_eq!(env2.source_event_id.as_deref(), Some("evt_abc123"));
    assert_eq!(env2.received_via, "blob_export");
    let consent = env2.consent.expect("consent present");
    assert!(consent.analytics && !consent.marketing && consent.functional);
}
