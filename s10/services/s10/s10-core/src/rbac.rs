//! Role-based redaction of query results.
//!
//! Operators and tenant admins see envelopes in full. A viewer sees their own
//! signals in full but their coworkers' signals only as anonymized telemetry:
//! no envelope body, no attributes, no identity, and route-like names with
//! their ID-bearing segments fuzzed to `:id`.

use serde_json::{json, Map, Value};

use crate::auth::{Principal, Role};
use crate::store::EnvelopeRow;

/// Make a route safe to show to a coworker: drop any query string / fragment
/// and replace ID-like path segments with `:id`. Non-route names (event names
/// such as `signup`) are returned unchanged.
///
/// `/users/4823/orders/a1b2c3d4e5f6a7b8` → `/users/:id/orders/:id`
pub fn fuzz_route(name: &str) -> String {
    let path = name.split(['?', '#']).next().unwrap_or(name);
    if !path.starts_with('/') {
        return path.to_string();
    }
    path.split('/')
        .map(|seg| if looks_like_id(seg) { ":id" } else { seg })
        .collect::<Vec<_>>()
        .join("/")
}

/// Heuristic: does a path segment carry an identifier that must not leak?
fn looks_like_id(seg: &str) -> bool {
    if seg.len() < 2 {
        return false;
    }
    let digits = seg.chars().filter(|c| c.is_ascii_digit()).count();
    // All digits — numeric IDs.
    if digits == seg.len() {
        return true;
    }
    // UUID.
    if seg.len() == 36
        && seg.split('-').count() == 5
        && seg.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return true;
    }
    // Long hex string — hashes, tokens.
    if seg.len() >= 16 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    // ULID — 26 Crockford-base32 chars.
    if seg.len() == 26 && digits > 0 && seg.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    // Long mixed-alphanumeric token containing digits.
    if seg.len() >= 12
        && digits > 0
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return true;
    }
    false
}

/// Apply role-based redaction to a batch of envelope rows.
pub fn redact_rows(principal: &Principal, rows: Vec<EnvelopeRow>) -> Vec<Value> {
    rows.into_iter()
        .map(|row| redact_row(principal, &row))
        .collect()
}

fn redact_row(principal: &Principal, row: &EnvelopeRow) -> Value {
    let envelope: Value = serde_json::from_str(&row.envelope).unwrap_or(Value::Null);
    if can_see_full_envelope(principal, &envelope) {
        full_row(row)
    } else {
        anonymized_row(row)
    }
}

/// Can this caller see the whole envelope? Admins can see anything in their
/// scope. A viewer can only see envelopes whose `identity.distinct_id` is
/// their own; everyone else's comes back anonymized (or not at all).
pub fn can_see_full_envelope(principal: &Principal, envelope: &Value) -> bool {
    match principal.role {
        Role::Operator | Role::TenantAdmin => true,
        Role::Viewer => {
            let owner = envelope
                .get("identity")
                .and_then(|i| i.get("distinct_id"))
                .and_then(Value::as_str);
            matches!((principal.subject.as_deref(), owner), (Some(me), Some(owner)) if me == owner)
        }
    }
}

/// The full row, with the envelope JSON parsed out.
fn full_row(row: &EnvelopeRow) -> Value {
    let envelope: Value =
        serde_json::from_str(&row.envelope).unwrap_or_else(|_| json!(row.envelope));
    json!({
        "tenant_id": row.tenant_id,
        "signal_id": row.signal_id,
        "kind": row.kind,
        "ingested_at_ms": row.ingested_at_ms,
        "envelope": envelope,
    })
}

/// A coworker's signal reduced to anonymous telemetry. The envelope, its
/// attributes, body, identity, and context never leave the service.
fn anonymized_row(row: &EnvelopeRow) -> Value {
    let envelope: Value = serde_json::from_str(&row.envelope).unwrap_or(Value::Null);
    let mut out = Map::new();
    out.insert("tenant_id".into(), json!(row.tenant_id));
    out.insert("kind".into(), json!(row.kind));
    out.insert("ingested_at_ms".into(), json!(row.ingested_at_ms));
    out.insert("anonymized".into(), json!(true));

    if let Some(name) = envelope.get("name").and_then(Value::as_str) {
        out.insert("route".into(), json!(fuzz_route(name)));
    }
    // `measurements` are numeric telemetry (Web Vitals, latency, counters).
    if let Some(m) = envelope.get("measurements").filter(|v| v.is_object()) {
        out.insert("measurements".into(), m.clone());
    }
    // Severity is a level, not a message — safe telemetry.
    if let Some(sev) = envelope.get("severity").and_then(Value::as_str) {
        out.insert("severity".into(), json!(sev));
    }
    // Span status is an outcome enum, not payload.
    if let Some(status) = envelope
        .get("span")
        .and_then(|s| s.get("status"))
        .and_then(Value::as_str)
    {
        out.insert("span_status".into(), json!(status));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer(subject: Option<&str>) -> Principal {
        Principal {
            role: Role::Viewer,
            tenant: Some("rust-blog".into()),
            subject: subject.map(str::to_string),
        }
    }

    #[test]
    fn viewer_sees_only_their_own_full_envelope() {
        let mine = json!({"identity": {"distinct_id": "u42"}});
        let theirs = json!({"identity": {"distinct_id": "u7"}});
        let anonymous = json!({"name": "/home"});
        assert!(can_see_full_envelope(&viewer(Some("u42")), &mine));
        assert!(!can_see_full_envelope(&viewer(Some("u42")), &theirs));
        assert!(!can_see_full_envelope(&viewer(Some("u42")), &anonymous));
        // A generic viewer (act-as, no subject) owns nothing.
        assert!(!can_see_full_envelope(&viewer(None), &mine));
    }

    #[test]
    fn admins_see_every_full_envelope() {
        let theirs = json!({"identity": {"distinct_id": "u7"}});
        for role in [Role::Operator, Role::TenantAdmin] {
            let p = Principal {
                role,
                tenant: None,
                subject: None,
            };
            assert!(can_see_full_envelope(&p, &theirs));
        }
    }

    fn row(envelope: &str) -> EnvelopeRow {
        EnvelopeRow {
            tenant_id: "rust-blog".into(),
            signal_id: "01HXYZ".into(),
            kind: "page".into(),
            ingested_at_ms: 1_700_000_000_000,
            envelope: envelope.to_string(),
        }
    }

    #[test]
    fn looks_like_id_edge_cases() {
        // Each id below is caught by exactly one rule, so breaking any rule
        // fails this test.
        let ids = [
            "12",                                   // all digits (2 is the minimum)
            "abcdefab-abcd-abcd-abcd-abcdefabcdef", // uuid with no digits
            "abcdefabcdefabcd",                     // 16 hex letters, no digits
            "a1b2c3d4e5f6",                         // 12-char token with digits
            "sess_9f8e-7d6c",                       // token with _ and -
        ];
        let not_ids = [
            "7",                                    // one char
            "post-1",                               // short slug
            "a1b2c3d4e5f",                          // 11 chars
            "abcdefabcdefabc",                      // 15 hex letters, no digits
            "hello-world-blog",                     // long, no digits
            "ABCDEFGHJKMNPQRSTVWXYZABCD",           // 26 letters, no digits
            "abcdefab-abcd-abcd-abcd-abcdefabcdeg", // uuid shape, not hex
            "abcdefab-abcd-abcdabcde-abcdefabcdef", // 36 chars, 4 parts
            "a1b2c3d4e5f6!",                        // punctuation
        ];
        for id in ids {
            assert!(looks_like_id(id), "{id} should count as an id");
        }
        for seg in not_ids {
            assert!(!looks_like_id(seg), "{seg} should not count as an id");
        }
    }

    #[test]
    fn redact_rows_keeps_every_row_and_redacts_per_row() {
        let rows = vec![
            row(r#"{"name":"/a","identity":{"distinct_id":"u42"},"body":"mine"}"#),
            row(r#"{"name":"/users/77","identity":{"distinct_id":"u7"},"body":"theirs"}"#),
        ];
        let out = redact_rows(&viewer(Some("u42")), rows);
        assert_eq!(out.len(), 2);
        assert!(out[0].to_string().contains("mine"));
        assert_eq!(out[1]["anonymized"], json!(true));
        assert_eq!(out[1]["route"], json!("/users/:id"));
        assert!(!out[1].to_string().contains("theirs"));
        assert!(!out[1].to_string().contains("u7"));
    }

    #[test]
    fn fuzz_route_replaces_id_segments() {
        assert_eq!(
            fuzz_route("/users/4823/orders/991"),
            "/users/:id/orders/:id"
        );
        assert_eq!(
            fuzz_route("/u/01ARZ3NDEKTSV4RRFFQ69G5FAV"),
            "/u/:id",
            "ulid segment"
        );
        assert_eq!(
            fuzz_route("/t/550e8400-e29b-41d4-a716-446655440000"),
            "/t/:id",
            "uuid segment"
        );
        assert_eq!(
            fuzz_route("/blob/a1b2c3d4e5f6a7b8c9"),
            "/blob/:id",
            "long hex segment"
        );
    }

    #[test]
    fn fuzz_route_keeps_normal_segments_and_drops_query() {
        assert_eq!(fuzz_route("/blog/post-1"), "/blog/post-1");
        assert_eq!(fuzz_route("/users/4823?token=abc"), "/users/:id");
        assert_eq!(fuzz_route("signup"), "signup", "non-route name untouched");
    }

    #[test]
    fn viewer_sees_own_signal_in_full() {
        let principal = Principal {
            role: Role::Viewer,
            tenant: Some("rust-blog".into()),
            subject: Some("u42".into()),
        };
        let r =
            row(r#"{"name":"/x","identity":{"distinct_id":"u42"},"attributes":{"secret":"s"}}"#);
        let out = redact_row(&principal, &r);
        assert!(out.get("envelope").is_some(), "own row keeps envelope");
        assert_eq!(out["envelope"]["attributes"]["secret"], "s");
    }

    #[test]
    fn viewer_sees_coworker_signal_anonymized() {
        let principal = Principal {
            role: Role::Viewer,
            tenant: Some("rust-blog".into()),
            subject: Some("u42".into()),
        };
        let r = row(
            r#"{"name":"/users/999/profile","identity":{"distinct_id":"coworker"},
                "attributes":{"secret":"s"},"measurements":{"lcp_ms":1200.0},"severity":"info"}"#,
        );
        let out = redact_row(&principal, &r);
        assert!(out.get("envelope").is_none(), "coworker row drops envelope");
        assert_eq!(out["anonymized"], json!(true));
        assert_eq!(out["route"], "/users/:id/profile");
        assert_eq!(out["measurements"]["lcp_ms"], 1200.0);
        assert_eq!(out["severity"], "info");
        let serialized = out.to_string();
        assert!(!serialized.contains("secret"), "no attributes leak");
        assert!(!serialized.contains("coworker"), "no identity leaks");
    }

    #[test]
    fn tenant_admin_sees_everything_in_full() {
        let principal = Principal {
            role: Role::TenantAdmin,
            tenant: Some("rust-blog".into()),
            subject: None,
        };
        let r = row(r#"{"name":"/x","identity":{"distinct_id":"anyone"}}"#);
        let out = redact_row(&principal, &r);
        assert!(out.get("envelope").is_some());
    }
}
