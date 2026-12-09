//! Evil-user tests for s10-query: a caller with a real but limited key trying
//! to see another tenant's data, raise their own role, or knock the service
//! over with silly inputs.

mod common;

use common::{App, ADMIN, QUERY, VIEWER_U1};
use serde_json::{json, Value};

async fn app_with_two_tenants() -> App {
    let app = App::spawn().await;
    app.seed_bug("acme-1", "u1").await;
    app.seed_bug("acme-2", "u2").await;
    app.store
        .seed(
            "other",
            "bug",
            json!({"signal_id": "other-1", "kind": "bug", "name": "secret", "identity": {"distinct_id": "x"}}),
        )
        .await;
    app
}

fn tenants_in(rows: &Value) -> Vec<String> {
    rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["tenant_id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_tenant_key_cannot_ask_for_another_tenant() {
    let app = app_with_two_tenants().await;
    let (status, body) = app
        .post(QUERY, "/v1/admin/query", json!({"tenant_id": "other"}))
        .await;
    // Either refused outright, or quietly pinned to its own tenant.
    if status == 200 {
        assert!(tenants_in(&body).iter().all(|t| t == "acme"), "{body}");
    } else {
        assert_eq!(status, 403);
    }
    let (status, _) = app.get(QUERY, "/v1/admin/envelope/other-1").await;
    assert_eq!(status, 404, "read another tenant's envelope by id");
}

#[tokio::test]
async fn act_as_can_only_go_down() {
    let app = app_with_two_tenants().await;
    let (status, body) = app
        .get_with(
            VIEWER_U1,
            "/v1/admin/envelope/acme-2",
            &[("x-s10-act-as", "operator")],
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "act_as_escalation");

    let (status, _) = app
        .get_with(
            QUERY,
            "/v1/admin/envelope/acme-1",
            &[("x-s10-act-as", "root")],
        )
        .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_scoped_key_cannot_hop_tenants_with_the_act_as_tenant_header() {
    let app = app_with_two_tenants().await;
    let (status, body) = app
        .get_with(
            QUERY,
            "/v1/admin/envelope/other-1",
            &[("x-s10-act-as", "viewer"), ("x-s10-act-as-tenant", "other")],
        )
        .await;
    assert_eq!(status, 404, "{body}");
}

#[tokio::test]
async fn operator_dropping_to_viewer_sees_what_a_viewer_sees() {
    let app = app_with_two_tenants().await;
    let (status, body) = app
        .get_with(
            ADMIN,
            "/v1/admin/envelope/acme-1",
            &[("x-s10-act-as", "viewer"), ("x-s10-act-as-tenant", "acme")],
        )
        .await;
    // A generic viewer owns nothing, so no full envelope.
    assert_eq!(status, 404, "{body}");
}

#[tokio::test]
async fn viewers_get_coworkers_anonymized_and_cannot_filter_on_identity() {
    let app = app_with_two_tenants().await;
    let (status, body) = app.post(VIEWER_U1, "/v1/admin/query", json!({})).await;
    assert_eq!(status, 200, "{body}");
    for row in body["rows"].as_array().unwrap() {
        assert_ne!(row["tenant_id"], "other");
        let is_coworker = row.get("anonymized") == Some(&json!(true));
        let text = row.to_string();
        if is_coworker {
            assert!(
                !text.contains("secret stack"),
                "coworker payload leaked: {text}"
            );
            assert!(!text.contains("u2"), "coworker identity leaked: {text}");
        }
    }

    let (status, _) = app
        .post(
            VIEWER_U1,
            "/v1/admin/query",
            json!({"attribute_filters": {"identity.distinct_id": "u2"}}),
        )
        .await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn silly_numbers_do_not_crash_anything() {
    let app = app_with_two_tenants().await;
    for body in [
        json!({"limit": i64::MAX, "offset": i64::MIN}),
        json!({"limit": -1, "offset": -1}),
        json!({"from_ms": i64::MAX, "to_ms": i64::MIN}),
    ] {
        let (status, resp) = app.post(ADMIN, "/v1/admin/query", body.clone()).await;
        assert!(status == 200 || status == 400, "{body} -> {status} {resp}");
    }
    for path in [
        "/v1/timeseries?from_ms=-9223372036854775808&to_ms=9223372036854775807",
        "/v1/correlate?distinct_id=u1&window_ms=-9223372036854775808",
        "/v1/correlate?distinct_id=u1&window_ms=9223372036854775807&to_ms=-9223372036854775808",
        "/v1/logs?signal_id=x&window_ms=18446744073709551615&tenant_id=acme",
        "/v1/funnel?steps=a,b&window_hours=-5&tenant_id=acme",
        "/v1/retention?cohort_event=a&periods=999999&tenant_id=acme",
    ] {
        let (status, body) = app.get(ADMIN, path).await;
        assert!(status < 500, "{path} -> {status} {body}");
    }
    let (status, _) = app.get(ADMIN, "/health").await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn odd_signal_ids_stay_signal_ids() {
    let app = app_with_two_tenants().await;
    for id in [
        "..%2Ftenants",
        "%00",
        "'%20OR%201=1--",
        "a%2F..%2F..%2Fhealth",
    ] {
        let (status, body) = app.get(ADMIN, &format!("/v1/admin/envelope/{id}")).await;
        assert_eq!(status, 404, "{id} -> {body}");
    }
}

#[tokio::test]
async fn admin_only_routes_refuse_tenant_keys() {
    let app = app_with_two_tenants().await;
    for path in ["/v1/admin/rejections", "/v1/admin/scrub-events"] {
        for key in [QUERY, VIEWER_U1] {
            let (status, _) = app.get(key, path).await;
            assert!(
                status == 401 || status == 403,
                "{key} on {path} -> {status}"
            );
        }
    }
}
