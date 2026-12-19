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
    let rows = app.mock_store().rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "span");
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
