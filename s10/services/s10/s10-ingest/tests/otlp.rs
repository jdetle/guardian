use base64::{engine::general_purpose::STANDARD, Engine as _};
use opentelemetry_proto::tonic::collector::trace::v1::{
    ExportTraceServiceRequest, ExportTraceServiceResponse,
};
use prost::Message;
use reqwest::Method;
use s10_ingest::test_support::{TestApp, TEST_KEY};

const TRACE: &str = include_str!("trace.json");

#[tokio::test]
async fn trace_wire_formats_and_partial_success() {
    let app = TestApp::spawn().await;
    let auth = format!("Bearer {TEST_KEY}");
    let mut req: ExportTraceServiceRequest = serde_json::from_str(TRACE).unwrap();
    req.resource_spans[0].scope_spans[0].spans[1]
        .span_id
        .clear();
    let response = app
        .request(
            Method::POST,
            "/v1/traces",
            &[
                ("authorization", &auth),
                ("content-type", "application/x-protobuf"),
            ],
            req.encode_to_vec(),
        )
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(
        ExportTraceServiceResponse::decode(response.body)
            .unwrap()
            .partial_success
            .unwrap()
            .rejected_spans,
        1
    );
    // The whole export, then the one valid span from it.
    let rows = app.mock_store().rows().await;
    let kinds: Vec<_> = rows.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["otlp", "span"]);
    for (mime, body, status) in [
        ("application/json", TRACE, 200),
        ("text/plain", TRACE, 415),
        ("application/json", "bad", 400),
    ] {
        let response = app
            .request(
                Method::POST,
                "/v1/traces",
                &[("authorization", &auth), ("content-type", mime)],
                body,
            )
            .await;
        assert_eq!(response.status, status);
    }
}

/// The spans drop free-form attributes on purpose, so the whole export is the
/// only place that keeps model names, token counts and prompt text.
#[tokio::test]
async fn every_export_is_kept_whole_and_only_once() {
    let app = TestApp::spawn().await;
    let auth = format!("Bearer {TEST_KEY}");
    let mut trace: serde_json::Value = serde_json::from_str(TRACE).unwrap();
    trace["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["attributes"] = serde_json::json!([
        {"key": "gen_ai.request.model", "value": {"stringValue": "model-under-test"}}
    ]);
    let trace = trace.to_string();
    // The same export twice is a retry. The last two cannot be decoded.
    for (mime, body, status) in [
        ("application/json", trace.as_str(), 200),
        ("application/json", trace.as_str(), 200),
        ("application/json", "bad", 400),
        ("text/plain", "other", 415),
    ] {
        let response = app
            .request(
                Method::POST,
                "/v1/traces",
                &[("authorization", &auth), ("content-type", mime)],
                body.to_owned(),
            )
            .await;
        assert_eq!(response.status, status);
    }
    let rows = app.mock_store().rows().await;
    let kept: Vec<_> = rows
        .iter()
        .filter(|r| r.kind == "otlp")
        .map(|r| {
            let env: serde_json::Value = serde_json::from_str(&r.envelope).unwrap();
            let body = STANDARD.decode(env["payload_b64"].as_str().unwrap());
            String::from_utf8(body.unwrap()).unwrap()
        })
        .collect();
    assert_eq!(kept, [trace.as_str(), "bad", "other"]);
    let spans: Vec<_> = rows.iter().filter(|r| r.kind == "span").collect();
    assert_eq!(spans.len(), 2);
    assert!(spans
        .iter()
        .all(|r| !r.envelope.contains("model-under-test")));

    let refused = app
        .request(
            Method::POST,
            "/v1/traces",
            &[("authorization", "Bearer wrong")],
            trace,
        )
        .await;
    assert_eq!(refused.status, 401);
    assert_eq!(app.mock_store().rows().await.len(), rows.len());
}
