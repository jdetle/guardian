//! Webhook signature-failure + timestamp-skew tests for stripe/segment/github.
//!
//! When the secret env var is set, each adapter must reject a request with no
//! signature and a request whose body was tampered with. Stripe must also
//! reject an old timestamp. Without these checks, anyone could post data into
//! s10 through these endpoints.

use bytes::Bytes;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::sync::Mutex;

use s10_ingest::adapters::{github, segment, stripe};

// Tests share process-level env vars (STRIPE/GITHUB/SEGMENT_WEBHOOK_SECRET).
// Cargo runs tests in parallel by default, so they race. Serialize all
// signature tests through a single mutex.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn hmac_hex(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

// ── Stripe ───────────────────────────────────────────────────────────────────

fn stripe_signature(secret: &str, ts: i64, body: &[u8]) -> String {
    let payload = format!("{}.{}", ts, String::from_utf8_lossy(body));
    let sig = hmac_hex(secret, payload.as_bytes());
    format!("t={ts},v1={sig}")
}

#[test]
fn stripe_accepts_valid_signature() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("STRIPE_WEBHOOK_SECRET", "whsec_test_stripe_1");
    let body = br#"{"id":"evt_1","type":"checkout.session.completed","data":{"object":{}}}"#;
    let now = chrono::Utc::now().timestamp();
    let sig = stripe_signature("whsec_test_stripe_1", now, body);
    assert!(stripe::verify_signature(body, Some(&sig)).is_ok());
}

#[test]
fn stripe_rejects_tampered_body() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("STRIPE_WEBHOOK_SECRET", "whsec_test_stripe_2");
    let body = br#"{"id":"evt_1","amount":100}"#;
    let now = chrono::Utc::now().timestamp();
    let sig = stripe_signature("whsec_test_stripe_2", now, body);
    let tampered = br#"{"id":"evt_1","amount":1000000}"#;
    assert!(stripe::verify_signature(tampered, Some(&sig)).is_err());
}

#[test]
fn stripe_rejects_old_timestamp() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("STRIPE_WEBHOOK_SECRET", "whsec_test_stripe_3");
    let body = b"{}";
    // 10 minutes in the past — beyond the 5-min Stripe tolerance
    let stale = chrono::Utc::now().timestamp() - 600;
    let sig = stripe_signature("whsec_test_stripe_3", stale, body);
    let err = stripe::verify_signature(body, Some(&sig)).unwrap_err();
    assert!(err.contains("timestamp"), "got: {err}");
}

#[test]
fn stripe_rejects_missing_header() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("STRIPE_WEBHOOK_SECRET", "whsec_test_stripe_4");
    assert!(stripe::verify_signature(b"{}", None).is_err());
}

#[test]
fn stripe_permissive_when_secret_unset() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::remove_var("STRIPE_WEBHOOK_SECRET");
    assert!(stripe::verify_signature(b"{}", None).is_ok());
}

// ── GitHub ───────────────────────────────────────────────────────────────────

#[test]
fn github_accepts_valid_signature() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("GITHUB_WEBHOOK_SECRET", "gh_secret_1");
    let body = br#"{"action":"opened","pull_request":{"head":{"sha":"deadbeef"}}}"#;
    let sig = format!("sha256={}", hmac_hex("gh_secret_1", body));
    assert!(github::verify_signature(body, Some(&sig)).is_ok());
}

#[test]
fn github_rejects_tampered_body() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("GITHUB_WEBHOOK_SECRET", "gh_secret_2");
    let body = br#"{"action":"opened"}"#;
    let sig = format!("sha256={}", hmac_hex("gh_secret_2", body));
    let tampered = br#"{"action":"closed"}"#;
    assert!(github::verify_signature(tampered, Some(&sig)).is_err());
}

#[test]
fn github_rejects_missing_prefix() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("GITHUB_WEBHOOK_SECRET", "gh_secret_3");
    let body = b"{}";
    let sig = hmac_hex("gh_secret_3", body); // no sha256= prefix
    assert!(github::verify_signature(body, Some(&sig)).is_err());
}

#[test]
fn github_rejects_missing_header() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("GITHUB_WEBHOOK_SECRET", "gh_secret_4");
    assert!(github::verify_signature(b"{}", None).is_err());
}

#[test]
fn github_permissive_when_secret_unset() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::remove_var("GITHUB_WEBHOOK_SECRET");
    assert!(github::verify_signature(b"{}", None).is_ok());
}

// ── Segment ──────────────────────────────────────────────────────────────────

#[test]
fn segment_accepts_valid_signature() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("SEGMENT_WEBHOOK_SECRET", "seg_secret_1");
    let body = br#"{"type":"track","event":"signed_up","userId":"u1"}"#;
    let sig = hmac_hex("seg_secret_1", body);
    assert!(segment::verify_signature(body, Some(&sig)).is_ok());
}

#[test]
fn segment_rejects_tampered_body() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("SEGMENT_WEBHOOK_SECRET", "seg_secret_2");
    let body = br#"{"type":"track","event":"signed_up","userId":"u1"}"#;
    let sig = hmac_hex("seg_secret_2", body);
    let tampered = br#"{"type":"track","event":"deleted_account","userId":"u1"}"#;
    assert!(segment::verify_signature(tampered, Some(&sig)).is_err());
}

#[test]
fn segment_rejects_missing_header() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("SEGMENT_WEBHOOK_SECRET", "seg_secret_3");
    assert!(segment::verify_signature(b"{}", None).is_err());
}

#[test]
fn segment_permissive_when_secret_unset() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::remove_var("SEGMENT_WEBHOOK_SECRET");
    assert!(segment::verify_signature(b"{}", None).is_ok());
}

// ── Adapter parse path: secret-set + bad sig => zero envelopes ───────────────

#[test]
fn parse_yields_no_envelopes_when_signature_invalid() {
    let _g = ENV_LOCK.lock().unwrap();
    std::env::set_var("STRIPE_WEBHOOK_SECRET", "whsec_test_stripe_parse");
    let body = Bytes::from_static(b"{\"id\":\"evt_1\",\"type\":\"foo\",\"data\":{\"object\":{}}}");
    let envelopes = stripe::parse(&body, Some("t=0,v1=00"), "tenant_x");
    assert!(envelopes.is_empty(), "bad sig must yield 0 envelopes");

    std::env::set_var("GITHUB_WEBHOOK_SECRET", "gh_secret_parse");
    let body = Bytes::from_static(b"{\"action\":\"opened\"}");
    let envelopes = github::parse(&body, Some("sha256=deadbeef"), "tenant_x");
    assert!(envelopes.is_empty(), "bad sig must yield 0 envelopes");
}
