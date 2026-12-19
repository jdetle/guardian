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
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;
    use tokio::time::{timeout, Duration};

    // Uploading a full oversized body races the early rejection. The server
    // must reject the declared length before inviting us to send any bytes.
    let request = format!(
        "POST /v2/envelopes HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {KEY}\r\n\
         Content-Type: application/x-ndjson\r\nContent-Length: {}\r\n\
         Expect: 100-continue\r\nConnection: close\r\n\r\n",
        app.addr(),
        8 * 1024 * 1024 + 1
    );
    let status = timeout(Duration::from_secs(5), async {
        let mut socket = TcpStream::connect(app.addr()).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut status = String::new();
        BufReader::new(socket).read_line(&mut status).await.unwrap();
        status
    })
    .await
    .expect("ingest waited for an oversized body");
    assert_eq!(status.split_whitespace().nth(1), Some("413"), "{status}");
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

#[tokio::test]
async fn chunked_body_more_than_8_mib_is_413() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;
    use tokio::time::{timeout, Duration};

    // Without a declared length the server has to enforce the limit as it reads.
    let app = TestApp::spawn().await;
    let size = 8 * 1024 * 1024 + 1;
    let request = format!(
        "POST /v2/envelopes HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {KEY}\r\n\
         Content-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n\
         Connection: close\r\n\r\n{size:x}\r\n",
        app.addr()
    );
    let status = timeout(Duration::from_secs(10), async {
        let mut socket = TcpStream::connect(app.addr()).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut chunk = vec![b'\n'; size];
        chunk.extend_from_slice(b"\r\n0\r\n\r\n");
        // An early 413 may close the write side before the final chunk marker.
        // Only a complete status line can establish that rejection succeeded.
        let (reader, mut writer) = socket.split();
        let mut reader = BufReader::new(reader);
        let mut status = String::new();
        let (sent, received) =
            tokio::join!(writer.write_all(&chunk), reader.read_line(&mut status));
        received.unwrap();
        assert!(
            status.ends_with("\r\n"),
            "incomplete response after {sent:?}"
        );
        status
    })
    .await
    .expect("ingest did not finish reading chunked upload");
    assert_eq!(status.split_whitespace().nth(1), Some("413"), "{status}");
}
