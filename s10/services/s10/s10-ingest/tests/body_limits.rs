//! Request size limits on `/v2/envelopes`.
//!
//! We accept up to 8 MiB of NDJSON after decompression. That cap applies to
//! the decompressed size, so a small gzip bomb can't sneak past it.

use std::io::Write;

use reqwest::Method;
use s10_ingest::test_support::TestApp;

const KEY: &str = "s10_ingest_test_abc123";

/// `n` valid envelope lines, padded so the body is roughly `target_bytes`.
fn ndjson_of_size(target_bytes: usize) -> String {
    let pad = "x".repeat(900);
    let mut out = String::new();
    while out.len() < target_bytes {
        let line = serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
            "occurred_at": "2026-10-07T12:00:00Z",
            "kind": "log",
            "name": "padding",
            "body": pad,
        });
        out.push_str(&line.to_string());
        out.push('\n');
    }
    out
}

fn gzip(body: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(body).unwrap();
    enc.finish().unwrap()
}

#[tokio::test]
async fn a_3_mib_batch_is_accepted() {
    let app = TestApp::spawn().await;
    let resp = app
        .post_envelopes_v2(KEY, ndjson_of_size(3 * 1024 * 1024))
        .await;
    assert_eq!(resp.status, 202);
}

#[tokio::test]
async fn more_than_8_mib_is_413() {
    let app = TestApp::spawn().await;
    let resp = app
        .post_envelopes_v2(KEY, ndjson_of_size(9 * 1024 * 1024))
        .await;
    assert_eq!(resp.status, 413);
}

#[tokio::test]
async fn a_gzip_bomb_is_413_even_though_it_is_small_on_the_wire() {
    let app = TestApp::spawn().await;
    let body = gzip(&vec![b'\n'; 64 * 1024 * 1024]);
    assert!(body.len() < 1024 * 1024, "compressed size {}", body.len());
    let auth = format!("Bearer {KEY}");
    let resp = app
        .request(
            Method::POST,
            "/v2/envelopes",
            &[
                ("authorization", &auth),
                ("content-type", "application/x-ndjson"),
                ("content-encoding", "gzip"),
            ],
            body,
        )
        .await;
    assert_eq!(resp.status, 413);
}
