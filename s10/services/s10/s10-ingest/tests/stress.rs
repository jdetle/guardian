//! Load tests for ingest: many clients at once must not lose, duplicate or
//! corrupt anything.
//!
//! The default sizes run in a few seconds. Set `S10_STRESS_SCALE=10` for a
//! heavier local run.

use std::sync::Arc;

use s10_ingest::test_support::{TestApp, TEST_KEY};

fn scale() -> usize {
    std::env::var("S10_STRESS_SCALE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
}

fn batch(n: usize) -> String {
    (0..n)
        .map(|i| {
            serde_json::json!({
                "schema_version": "s10/2",
                "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
                "occurred_at": "2026-10-07T12:00:00Z",
                "kind": "event",
                "name": "load",
                "attributes": {"i": i.to_string()},
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every line in every WAL file under `dir`.
fn wal_lines(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        for entry in std::fs::read_dir(&p).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let text = std::fs::read_to_string(&path).unwrap();
                out.extend(text.lines().map(str::to_string));
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_clients_lose_nothing_and_never_interleave_wal_lines() {
    let app = Arc::new(TestApp::spawn().await);
    let clients = 20 * scale();
    let batches = 5;
    let per_batch = 10;

    let mut tasks = Vec::new();
    for _ in 0..clients {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..batches {
                let resp = app.post_envelopes_v2(TEST_KEY, batch(per_batch)).await;
                assert_eq!(resp.status, 202);
                assert_eq!(resp.json()["accepted"], per_batch);
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    let expected = clients * batches * per_batch;
    assert_eq!(
        app.mock_store().write_count().await,
        expected,
        "rows lost or duplicated"
    );

    let lines = wal_lines(app.wal_path());
    assert_eq!(lines.len(), expected, "WAL line count");
    for line in &lines {
        // Interleaved writes would leave half-lines that don't parse.
        serde_json::from_str::<serde_json::Value>(line).expect("intact WAL line");
    }
}
