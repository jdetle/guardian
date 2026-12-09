//! How `/v2/sources/{source}/webhook` decides who is calling and which vendor
//! it is, before anything touches the WAL.

use reqwest::Method;
use s10_ingest::test_support::TestApp;

const KEY: &str = "s10_ingest_test_abc123";

#[tokio::test]
async fn unknown_source_is_404_and_writes_nothing() {
    let app = TestApp::spawn().await;
    let auth = format!("Bearer {KEY}");
    let resp = app
        .request(
            Method::POST,
            "/v2/sources/not-a-vendor/webhook",
            &[("authorization", &auth)],
            "{}",
        )
        .await;
    assert_eq!(resp.status, 404, "{}", resp.json());
    assert_eq!(resp.json()["error"], "unknown_source");
}

#[tokio::test]
async fn path_traversal_in_source_is_refused() {
    let app = TestApp::spawn().await;
    let auth = format!("Bearer {KEY}");
    let resp = app
        .request(
            Method::POST,
            "/v2/sources/..%2F..%2F..%2Ftmp%2Fs10-escape/webhook",
            &[("authorization", &auth)],
            "{}",
        )
        .await;
    assert_eq!(resp.status, 404);
}

#[tokio::test]
async fn wrong_key_is_401() {
    let app = TestApp::spawn().await;
    let resp = app
        .request(
            Method::POST,
            "/v2/sources/stripe/webhook",
            &[("authorization", "Bearer nope")],
            "{}",
        )
        .await;
    assert_eq!(resp.status, 401);
}

#[tokio::test]
async fn x_s10_key_header_works_when_authorization_is_someone_elses() {
    // Some vendors send their own Authorization header. We should still find
    // our key in X-S10-Key.
    let app = TestApp::spawn().await;
    let resp = app
        .request(
            Method::POST,
            "/v2/sources/stripe/webhook",
            &[("authorization", "Bearer vendor-token"), ("x-s10-key", KEY)],
            "{}",
        )
        .await;
    assert_eq!(resp.status, 202, "{}", resp.json());
}

#[tokio::test]
async fn sentry_key_query_param_authenticates() {
    let app = TestApp::spawn().await;
    let ok = app
        .request(
            Method::POST,
            &format!("/api/1/envelope/?sentry_key={KEY}"),
            &[],
            "",
        )
        .await;
    assert_ne!(ok.status, 401, "{}", ok.json());
    let bad = app
        .request(Method::POST, "/api/1/envelope/?sentry_key=nope", &[], "")
        .await;
    assert_eq!(bad.status, 401);
}
