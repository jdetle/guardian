//! The Sentry-compatible endpoint, `/api/{project}/envelope/`.
//!
//! These use payload shapes real SDKs send, which differ from each other more
//! than the Sentry docs suggest.

use reqwest::Method;
use s10_ingest::adapters::sentry::{parse_sentry_envelope, sentry_key_from_auth_header};
use s10_ingest::test_support::TestApp;
use serde_json::json;

const KEY: &str = "s10_ingest_test_abc123";

fn envelope(items: &[(serde_json::Value, String)]) -> Vec<u8> {
    let mut out = br#"{"event_id":"9ec79c33ec9942ab8353589fcb2e04dc"}"#.to_vec();
    for (header, payload) in items {
        out.push(b'\n');
        out.extend(header.to_string().into_bytes());
        out.push(b'\n');
        out.extend(payload.as_bytes());
    }
    out
}

fn type_error(event_id: &str) -> String {
    json!({
        "event_id": event_id,
        "level": "error",
        "timestamp": 1_760_000_000.5,
        "exception": {"values": [{
            "type": "TypeError",
            "value": "x is undefined",
            "stacktrace": {"frames": [
                {"function": "main", "filename": "app.js", "lineno": 1, "colno": 1},
                {"function": "render", "filename": "app.js", "lineno": 42, "colno": 7}
            ]}
        }]}
    })
    .to_string()
}

#[test]
fn identical_errors_share_one_fingerprint_after_ingest() {
    // The adapter leaves the fingerprint empty; ingest derives it from the
    // message and stack, so two occurrences of one bug group together.
    let (a, _) = parse_sentry_envelope(
        &envelope(&[(json!({"type": "event"}), type_error("aaaa"))]),
        "t",
    );
    let (b, _) = parse_sentry_envelope(
        &envelope(&[(json!({"type": "event"}), type_error("bbbb"))]),
        "t",
    );
    let (mut a, mut b) = (a.into_iter().next().unwrap(), b.into_iter().next().unwrap());
    assert_eq!(a.bug.as_ref().unwrap().fingerprint, None);
    s10_core::fingerprint::ensure_fingerprint(&mut a);
    s10_core::fingerprint::ensure_fingerprint(&mut b);
    assert_eq!(a.bug.unwrap().fingerprint, b.bug.unwrap().fingerprint);
    assert_eq!(a.source_event_id.as_deref(), Some("aaaa"));
}

#[test]
fn custom_fingerprint_is_respected_unless_it_asks_for_default() {
    let with = |fp: serde_json::Value| {
        let payload = json!({"level": "error", "message": "boom", "fingerprint": fp}).to_string();
        let (envs, _) =
            parse_sentry_envelope(&envelope(&[(json!({"type": "event"}), payload)]), "t");
        envs.into_iter().next().unwrap().bug.unwrap().fingerprint
    };
    assert!(with(json!(["checkout", "stripe-timeout"])).is_some());
    assert_eq!(with(json!(["{{ default }}"])), None);
    assert_eq!(with(json!(["{{ default }}", "extra"])), None);
}

#[test]
fn lenient_fields_from_real_sdks_parse() {
    // Python: ISO timestamp. JS: numeric user id. Logging: message object.
    // Some SDKs: tags as a list of pairs.
    let payload = json!({
        "level": "error",
        "timestamp": "2026-10-07T12:00:00.250Z",
        "user": {"id": 123},
        "message": {"formatted": "db timeout after 30s"},
        "tags": [["region", "eu"], ["tier", "pro"]]
    })
    .to_string();
    let (envs, skipped) =
        parse_sentry_envelope(&envelope(&[(json!({"type": "event"}), payload)]), "t");
    assert_eq!(skipped, 0);
    let env = &envs[0];
    assert_eq!(env.occurred_at.timestamp_millis(), 1_791_374_400_250);
    assert_eq!(
        env.identity.as_ref().unwrap().distinct_id.as_deref(),
        Some("123")
    );
    assert_eq!(env.name.as_deref(), Some("db timeout after 30s"));
    assert!(env.attributes.contains_key("sentry.tag.region"));
}

#[test]
fn length_framed_payloads_can_contain_newlines() {
    // An attachment with embedded newlines, then an event. Without honouring
    // `length` the event would be read as garbage.
    let attachment = "line one\nline two\nline three";
    let event = json!({"level": "error", "message": "after attachment"}).to_string();
    let body = envelope(&[
        (
            json!({"type": "attachment", "length": attachment.len()}),
            attachment.to_string(),
        ),
        (json!({"type": "event", "length": event.len()}), event),
    ]);
    let (envs, skipped) = parse_sentry_envelope(&body, "t");
    assert_eq!(skipped, 1, "the attachment is skipped");
    assert_eq!(envs.len(), 1);
    assert_eq!(envs[0].name.as_deref(), Some("after attachment"));
}

#[test]
fn x_sentry_auth_header_parsing() {
    assert_eq!(
        sentry_key_from_auth_header("Sentry sentry_version=7, sentry_key=abc, sentry_client=x/1"),
        Some("abc")
    );
    assert_eq!(sentry_key_from_auth_header("Bearer abc"), None);
    assert_eq!(sentry_key_from_auth_header("Sentry sentry_key="), None);
}

#[tokio::test]
async fn server_sdks_can_authenticate_with_x_sentry_auth() {
    let app = TestApp::spawn().await;
    let auth = format!("Sentry sentry_version=7, sentry_key={KEY}");
    let body = envelope(&[(json!({"type": "event"}), type_error("cccc"))]);
    let resp = app
        .request(
            Method::POST,
            "/api/1/envelope/",
            &[("x-sentry-auth", &auth)],
            body,
        )
        .await;
    assert_eq!(resp.status, 200, "{}", resp.json());
    assert_eq!(resp.json()["accepted"], 1);
    assert_eq!(app.mock_store().count_by_kind("bug").await, 1);
}

#[test]
fn frames_keep_their_fields_with_the_crash_site_first() {
    let payload = json!({ "level": "error", "exception": { "values": [{
        "type": "Timeout",
        "stacktrace": { "frames": [
            { "function": "main", "filename": "/app/src/main.py", "lineno": 9, "in_app": true },
            { "function": "poll", "abs_path": "/usr/lib/python3/ssl.py", "lineno": 4, "colno": 0, "in_app": false },
            { "module": "com.example.Pay" }
        ]}
    }]}})
    .to_string();
    let (envs, _) = parse_sentry_envelope(&envelope(&[(json!({"type": "event"}), payload)]), "t");
    let frames = &envs[0].bug.as_ref().unwrap().frames;
    assert_eq!(frames[0].path, None, "a module is not a path");
    assert_eq!(frames[1].path.as_deref(), Some("/usr/lib/python3/ssl.py"));
    assert_eq!((frames[1].column, frames[1].in_app), (None, Some(false)));
    assert_eq!(
        (frames[2].path.as_deref(), frames[2].line),
        (Some("/app/src/main.py"), Some(9))
    );
}
