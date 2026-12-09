//! s10-rust SDK acceptance tests.
//!
//! The first tests cover the basics: the macros, the client, the axum layer,
//! and making sure send errors never reach the caller. The later ones cover
//! background batching, measurements and `ai.usage`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::{routing::get, Router};
use s10_rust::{bug, event, span, S10Client, S10Layer};
use tokio::net::TcpListener;

// ── Test harness: a mock ingest server that captures envelopes ───────────────

struct MockIngestServer {
    addr: SocketAddr,
    captures: Arc<tokio::sync::Mutex<Vec<serde_json::Value>>>,
    requests: Arc<AtomicUsize>,
}

impl MockIngestServer {
    async fn spawn() -> Self {
        let captures = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let requests = Arc::new(AtomicUsize::new(0));
        let caps_clone = captures.clone();
        let reqs_clone = requests.clone();

        let app = Router::new().route(
            "/v2/envelopes",
            axum::routing::post(move |body: axum::body::Bytes| {
                let caps = caps_clone.clone();
                let reqs = reqs_clone.clone();
                async move {
                    reqs.fetch_add(1, Ordering::SeqCst);
                    for line in body.split(|&b| b == b'\n') {
                        if line.is_empty() {
                            continue;
                        }
                        if let Ok(env) = serde_json::from_slice::<serde_json::Value>(line) {
                            caps.lock().await.push(env);
                        }
                    }
                    axum::http::StatusCode::ACCEPTED
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        Self {
            addr,
            captures,
            requests,
        }
    }

    fn ingest_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    async fn captured(&self) -> Vec<serde_json::Value> {
        self.captures.lock().await.clone()
    }

    /// Number of POST /v2/envelopes requests received.
    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    async fn wait_for_capture(&self, count: usize, timeout_ms: u64) -> Vec<serde_json::Value> {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let captured = self.captured().await;
            if captured.len() >= count {
                return captured;
            }
            if std::time::Instant::now() >= deadline {
                panic!(
                    "Timed out waiting for {count} captured envelopes; got {}",
                    captured.len()
                );
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn make_client(server: &MockIngestServer) -> S10Client {
    S10Client::new(server.ingest_url(), "s10_ingest_test_abc123".to_string())
}

// ── C1: event! macro compiles and returns an EnvelopeBuilder ─────────────────

#[test]
fn c1_event_macro_compiles() {
    // We can't call send without a runtime, but we can verify the builder type.
    let _builder = event!("signup_completed", { "plan" => "pro" });
    // If this compiles, the test passes.
}

// ── C2: event! → send → mock server captures kind=event ──────────────────────

#[tokio::test]
async fn c2_event_send_captured_by_mock() {
    let server = MockIngestServer::spawn().await;
    let client = make_client(&server);

    event!("signup_completed", { "plan" => "pro" })
        .send(&client)
        .await;
    client.flush().await;

    let captured = server.wait_for_capture(1, 2000).await;
    assert_eq!(captured.len(), 1);
    let env = &captured[0];
    assert_eq!(env["kind"], "event");
    assert_eq!(env["name"], "signup_completed");
    assert_eq!(env["attributes"]["plan"], "pro");
}

// ── C3: bug! macro produces kind=bug with stack ──────────────────────────────

#[tokio::test]
async fn c3_bug_macro_sends_bug_envelope() {
    let server = MockIngestServer::spawn().await;
    let client = make_client(&server);

    let err = anyhow::anyhow!("database connection failed");
    bug!(err).send(&client).await;
    client.flush().await;

    let captured = server.wait_for_capture(1, 2000).await;
    let env = &captured[0];
    assert_eq!(env["kind"], "bug");
    let stack = env["bug"]["stack"].as_str().unwrap_or("");
    assert!(
        stack.contains("database connection failed")
            || env["name"].as_str().unwrap_or("").contains("database"),
        "Expected error message in bug envelope, got: {env}"
    );
}

// ── C4: span! wraps async fn, emits kind=span with time range ────────────────

#[tokio::test]
async fn c4_span_macro_emits_span_with_time_range() {
    let server = MockIngestServer::spawn().await;
    let client = make_client(&server);

    let result = span!("db_query", client, async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        Ok::<i32, anyhow::Error>(42)
    })
    .await;

    assert_eq!(result.unwrap(), 42);
    client.flush().await;

    let captured = server.wait_for_capture(1, 2000).await;
    let env = &captured[0];
    assert_eq!(env["kind"], "span");
    assert_eq!(env["name"], "db_query");

    let start_ms = env["span"]["start_time"].as_i64().unwrap_or(0);
    let end_ms = env["span"]["end_time"].as_i64().unwrap_or(0);
    assert!(start_ms > 0, "start_time must be non-zero");
    assert!(end_ms >= start_ms, "end_time must be >= start_time");
}

// ── C5: S10Layer wraps axum router, emits 1 span per request ─────────────────

#[tokio::test]
async fn c5_s10_layer_emits_span_per_request() {
    let mock = MockIngestServer::spawn().await;
    let client = make_client(&mock);

    // Build an axum server with S10Layer (the layer keeps its own clone).
    let app_router = Router::new()
        .route("/ping", get(|| async { "pong" }))
        .route("/users/12345", get(|| async { "u" }))
        .route("/health", get(|| async { "ok" }))
        .layer(S10Layer::new(client.clone()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });

    // /health is excluded from span emission; the other two emit one each.
    let resp = reqwest::get(format!("http://{app_addr}/health"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let resp = reqwest::get(format!("http://{app_addr}/ping"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let resp = reqwest::get(format!("http://{app_addr}/users/12345"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    client.flush().await;

    // Exactly 2 spans, both with the constant contract name + attrs.
    let captured = mock.wait_for_capture(2, 2000).await;
    assert_eq!(captured.len(), 2);
    for env in &captured {
        assert_eq!(env["kind"], "span");
        assert_eq!(env["name"], "http.server.request");
        assert_eq!(env["attributes"]["http.method"], "GET");
        assert_eq!(env["attributes"]["http.status_code"], "200");
        assert_eq!(env["span"]["status"], "ok");
    }
    // Identifier segments are templated so http.route stays low-cardinality.
    let routes: Vec<&str> = captured
        .iter()
        .filter_map(|e| e["attributes"]["http.route"].as_str())
        .collect();
    assert!(routes.contains(&"/ping"), "routes: {routes:?}");
    assert!(routes.contains(&"/users/:id"), "routes: {routes:?}");
}

// ── C6: 500 from mock ingest does not propagate to caller ────────────────────

#[tokio::test]
async fn c6_ingest_500_does_not_propagate() {
    // Server that always returns 500.
    let app = Router::new().route(
        "/v2/envelopes",
        axum::routing::post(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let client = S10Client::new(
        format!("http://{addr}"),
        "s10_ingest_test_abc123".to_string(),
    );

    // Neither send nor flush may panic or return Err — fire-and-forget.
    event!("test_event").send(&client).await;
    client.flush().await;
    // If we reach here without panic, the test passes.
}

// ── C7: many envelopes coalesce into a single batched request ────────────────

#[tokio::test]
async fn c7_envelopes_batched_into_one_request() {
    let server = MockIngestServer::spawn().await;
    let client = make_client(&server);

    // Default batch size is 32, so 5 envelopes stay buffered until flush.
    for i in 0..5 {
        event!("batched_event", { "i" => i }).send(&client).await;
    }
    client.flush().await;

    let captured = server.wait_for_capture(5, 2000).await;
    assert_eq!(captured.len(), 5);
    assert_eq!(
        server.request_count(),
        1,
        "5 envelopes under the batch size must coalesce into 1 POST"
    );
}

// ── C8: reaching batch_size triggers an eager flush with no manual flush ─────

#[tokio::test]
async fn c8_batch_size_triggers_eager_flush() {
    let server = MockIngestServer::spawn().await;
    let client = S10Client::builder(server.ingest_url(), "s10_ingest_test_abc123".to_string())
        .batch_size(3)
        .flush_interval(Duration::from_secs(60))
        .build();

    // The 3rd send hits batch_size and flushes — no explicit flush() call.
    for _ in 0..3 {
        event!("eager").send(&client).await;
    }

    let captured = server.wait_for_capture(3, 2000).await;
    assert_eq!(captured.len(), 3);
    assert_eq!(
        server.request_count(),
        1,
        "hitting batch_size must flush in a single POST"
    );
}

// ── C9: ai_usage builder emits measurements + provider/model attributes ──────

#[tokio::test]
async fn c9_ai_usage_records_measurements() {
    use s10_rust::EnvelopeBuilder;

    let server = MockIngestServer::spawn().await;
    let client = make_client(&server);

    EnvelopeBuilder::ai_usage("anthropic", "claude-sonnet-4-5")
        .tokens(1200, 340)
        .measurement("cost_usd", 0.0186)
        .send(&client)
        .await;
    client.flush().await;

    let captured = server.wait_for_capture(1, 2000).await;
    let env = &captured[0];
    assert_eq!(env["kind"], "event");
    assert_eq!(env["name"], "ai.usage");
    assert_eq!(env["attributes"]["ai.provider"], "anthropic");
    assert_eq!(env["attributes"]["ai.model"], "claude-sonnet-4-5");
    assert_eq!(env["measurements"]["input_tokens"], 1200.0);
    assert_eq!(env["measurements"]["output_tokens"], 340.0);
    assert_eq!(env["measurements"]["total_tokens"], 1540.0);
    assert_eq!(env["measurements"]["cost_usd"], 0.0186);
}

// ── Hostile ingest: the SDK must never hurt the app it runs in ───────────────

/// An "ingest" that accepts TCP connections and never answers.
async fn black_hole() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((sock, _)) = listener.accept().await {
            held.push(sock); // keep it open, say nothing
        }
    });
    addr
}

#[tokio::test]
async fn a_hung_ingest_cannot_grow_memory_or_block_the_app() {
    let addr = black_hole().await;
    let client = S10Client::builder(format!("http://{addr}"), "k")
        .batch_size(1)
        .queue_capacity(100)
        .build();
    let env = s10_rust::EnvelopeBuilder::new(s10_rust::SignalKind::Event)
        .name("tick")
        .build();

    // 10k sends must return promptly even though nothing is being drained.
    let started = std::time::Instant::now();
    for _ in 0..10_000 {
        client.send_envelope(&env).await;
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "send_envelope blocked"
    );
    assert!(
        client.dropped() >= 9_000,
        "dropped only {}",
        client.dropped()
    );
}

#[tokio::test]
async fn zero_flush_interval_does_not_kill_the_sender() {
    let server = MockIngestServer::spawn().await;
    let client = S10Client::builder(format!("http://{}", server.addr), "k")
        .flush_interval(Duration::ZERO)
        .build();
    client
        .send_envelope(
            &s10_rust::EnvelopeBuilder::new(s10_rust::SignalKind::Event)
                .name("x")
                .build(),
        )
        .await;
    client.flush().await;
    assert_eq!(server.captures.lock().await.len(), 1);
}

#[test]
fn non_finite_measurements_are_dropped_not_sent_as_null() {
    let env = s10_rust::EnvelopeBuilder::new(s10_rust::SignalKind::Event)
        .name("x")
        .measurement("ok", 1.5)
        .measurement("nan", f64::NAN)
        .measurement("inf", f64::INFINITY)
        .build();
    assert_eq!(env.measurements.len(), 1);
    let json = serde_json::to_string(&env).unwrap();
    assert!(!json.contains("null"), "{json}");
}
