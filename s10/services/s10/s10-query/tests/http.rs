//! s10-query's real routes, end to end over HTTP, with an in-memory store.
//!
//! These check the things only the full stack shows: which key gets which
//! answer, status codes, and response headers.

mod common;

use common::{App, ADMIN, OTHER_QUERY, QUERY, VIEWER_U1};

#[tokio::test]
async fn viewer_cannot_open_a_coworkers_envelope() {
    let app = App::spawn().await;
    app.seed_bug("mine", "u1").await;
    app.seed_bug("theirs", "u2").await;

    let (status, body) = app.get(VIEWER_U1, "/v1/admin/envelope/mine").await;
    assert_eq!(status, 200);
    assert_eq!(body["envelope"]["bug"]["stack"], "secret stack");

    let (status, body) = app.get(VIEWER_U1, "/v1/admin/envelope/theirs").await;
    assert_eq!(status, 404, "coworker envelope leaked: {body}");
}

#[tokio::test]
async fn admins_can_open_any_envelope_in_scope() {
    let app = App::spawn().await;
    app.seed_bug("theirs", "u2").await;
    for key in [ADMIN, QUERY] {
        let (status, _) = app.get(key, "/v1/admin/envelope/theirs").await;
        assert_eq!(status, 200, "key {key}");
    }
}

#[tokio::test]
async fn bad_or_missing_key_is_401() {
    let app = App::spawn().await;
    let (status, _) = app.get("nope", "/v1/admin/envelope/x").await;
    assert_eq!(status, 401);
    let resp = app
        .http
        .get(format!("{}/v1/admin/envelope/x", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
}

#[tokio::test]
async fn unknown_timeseries_granularity_is_400() {
    let app = App::spawn().await;
    let (status, body) = app.get(QUERY, "/v1/timeseries?granularity=fortnight").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "bad_granularity");

    let (status, body) = app.get(QUERY, "/v1/timeseries?granularity=day").await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["interval"], "day");
}

#[tokio::test]
async fn viewers_cannot_read_infrastructure_logs() {
    let app = App::spawn().await;
    let (status, _) = app.get(VIEWER_U1, "/v1/logs?signal_id=x").await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn operator_reading_logs_must_name_a_tenant() {
    let app = App::spawn().await;
    let (status, body) = app.get(ADMIN, "/v1/logs?signal_id=x").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "tenant_required");
    // With a tenant it gets past auth; this tenant just has no log source.
    let (status, body) = app.get(ADMIN, "/v1/logs?signal_id=x&tenant_id=acme").await;
    assert_eq!(status, 404);
    assert_eq!(body["error"], "no_log_source");
}

#[tokio::test]
async fn cors_is_off_by_default() {
    let app = App::spawn().await;
    let resp = app
        .http
        .get(format!("{}/health", app.base))
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert!(resp.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn ai_operation_lookup_finds_a_failed_attempt_and_the_final_success() {
    use serde_json::{json, Value};

    let app = App::spawn().await;
    let spans = [
        (
            "operation",
            "ai.operation",
            None,
            1000,
            1360,
            json!({"ai.outcome": "success"}),
            json!({}),
        ),
        (
            "queue",
            "ai.queue",
            Some("operation"),
            1000,
            1100,
            json!({}),
            json!({}),
        ),
        (
            "first",
            "ai.generation",
            Some("operation"),
            1100,
            1140,
            json!({
                "ai.attempt": "1",
                "ai.provider_request_id": "req-first/429",
                "ai.outcome": "retry",
                "ai.failure.reason": "rate_limit",
                "ai.failure.http_status": "429",
            }),
            json!({"provider_latency_ms": 40}),
        ),
        (
            "second",
            "ai.generation",
            Some("operation"),
            1160,
            1350,
            json!({
                "ai.attempt": "2",
                "ai.provider_request_id": "req-second",
                "ai.outcome": "success",
            }),
            json!({"provider_latency_ms": 180, "first_output_ms": 30}),
        ),
        (
            "tool",
            "ai.tool",
            Some("second"),
            1220,
            1270,
            json!({}),
            json!({}),
        ),
    ];
    for (id, name, parent, start, end, mut attributes, measurements) in spans {
        attributes["ai.operation_id"] = json!("operation-a");
        app.store.seed("acme", "span", json!({
            "tenant_id": "acme",
            "signal_id": id,
            "kind": "span",
            "name": name,
            "attributes": attributes,
            "measurements": measurements,
            "span": {"start_time": start, "end_time": end},
            "trace_context": {"trace_id": "trace-a", "span_id": id, "parent_span_id": parent},
            "body": {"prompt": "prompt text", "tool_arguments": "tool secret"},
        })).await;
    }

    let lookup = "/v1/llm/operations?provider_request_id=req-first%2F429";
    let (status, body) = app.get(VIEWER_U1, lookup).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["matched_signal_id"], "first");
    let trace = &body["operation_trace"];
    assert_eq!(trace["outcome"], "success");
    let steps = trace["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 5);
    let step = |id: &str| -> &Value { steps.iter().find(|s| s["signal_id"] == id).unwrap() };
    assert_eq!(step("queue")["duration_ms"], 100);
    assert_eq!(step("first")["http_status"], 429);
    assert_eq!(step("first")["outcome"], "retry");
    assert_eq!(step("first")["attempt"], 1);
    assert_eq!(step("first")["provider_latency_ms"], 40.0);
    assert!(step("first")["first_output_ms"].is_null());
    assert_eq!(step("second")["first_output_ms"], 30.0);
    assert_eq!(step("tool")["duration_ms"], 50);
    assert_eq!(step("tool")["parent_span_id"], "second");
    assert!(!body.to_string().contains("tool secret"));
    assert!(!body.to_string().contains("prompt text"));

    let (status, by_generation) = app.get(VIEWER_U1, "/v1/llm/generations/first").await;
    assert_eq!(status, 200);
    assert_eq!(by_generation["operation_trace"], *trace);
    assert_eq!(by_generation["generation"]["text_redacted"], true);

    let operation_lookup = "/v1/llm/operations?operation_id=operation-a";
    let (status, by_operation) = app.get(QUERY, operation_lookup).await;
    assert_eq!(status, 200);
    assert_eq!(by_operation["operation_trace"], *trace);
    assert_eq!(
        app.get(QUERY, "/v1/llm/operations?provider_request_id=req-first")
            .await
            .0,
        404
    );
    assert_eq!(app.get(ADMIN, lookup).await.0, 400);
    assert_eq!(
        app.get(QUERY, &format!("{lookup}&tenant=other")).await.0,
        403
    );
    for path in [lookup, operation_lookup, "/v1/llm/generations/first?"] {
        assert_eq!(app.get(OTHER_QUERY, path).await.0, 404);
        let sep = if path.ends_with('?') { "" } else { "&" };
        assert_eq!(
            app.get(ADMIN, &format!("{path}{sep}tenant=other")).await.0,
            404
        );
    }
}

#[tokio::test]
async fn llm_operations_report_counts_retries_costs_and_trace_links() {
    use serde_json::json;

    let app = App::spawn().await;
    let fixture = [
        (
            "a1",
            "first",
            1,
            "success",
            0,
            100,
            json!({"cost_usd": 0.02, "input_tokens": 10, "output_tokens": 5, "first_output_ms": 40, "queue_wait_ms": 20}),
        ),
        (
            "b1",
            "retry",
            1,
            "retry",
            100,
            200,
            json!({"cost_usd": 0.01, "input_tokens": 12, "output_tokens": 0}),
        ),
        (
            "b2",
            "retry",
            2,
            "success",
            300,
            500,
            json!({"input_tokens": 100, "output_tokens": 20, "first_output_ms": 50}),
        ),
        ("c1", "failure", 1, "failure", 1000, 1200, json!({})),
    ];
    for (signal, operation, attempt, outcome, start, end, measurements) in fixture {
        let env = json!({
            "signal_id": signal,
            "kind": "span",
            "name": "ai.generation",
            "resource": {"service_name": "api", "service_version": "v2"},
            "attributes": {
                "ai.operation_id": operation, "ai.attempt": attempt, "ai.outcome": outcome,
                "ai.model": "claude-haiku-4-5", "ai.provider": "anthropic", "ai.operation": "summarize"
            },
            "span": {"start_time": start, "end_time": end},
            "trace_context": {"trace_id": format!("trace-{signal}"), "span_id": signal},
            "measurements": measurements,
            "body": {"prompt": "sensitive content"},
        });
        app.store.seed("acme", "span", env.clone()).await;
        if signal == "b1" {
            app.store.seed("acme", "span", env).await;
        }
    }

    app.store
        .seed(
            "acme",
            "span",
            json!({
                "signal_id": "retry-root",
                "name": "ai.operation",
                "attributes": {"ai.operation_id": "retry", "ai.outcome": "success"},
                "span": {"start_time": 50, "end_time": 600},
                "trace_context": {"trace_id": "trace-b1"},
            }),
        )
        .await;

    let to_ms = chrono::Utc::now().timestamp_millis() + 1000;
    let (status, report) = app
        .get(
            ADMIN,
            &format!("/v1/llm/operation-metrics?group_by=release&to_ms={to_ms}"),
        )
        .await;
    assert_eq!(status, 200);
    for (service, operation, expected) in [
        ("api", "summarize", 4),
        ("wrong", "summarize", 0),
        ("api", "other", 0),
    ] {
        let url = format!("/v1/llm/operation-metrics?group_by=release&to_ms={to_ms}&service={service}&operation={operation}");
        let (code, scoped) = app.get(QUERY, &url).await;
        assert_eq!(code, 200);
        assert_eq!(scoped["totals"]["attempts"], expected);
    }
    let m = &report["totals"];
    assert_eq!(m["operations"], 3);
    assert_eq!(m["completed"], 2);
    assert_eq!(m["failed"], 1);
    assert_eq!(m["attempts"], 4);
    assert_eq!(m["retry_operations"], 1);
    assert_eq!(m["recovered"], 1);
    assert_eq!(m["retry_recovery_rate"], 1.0);
    assert_eq!(m["operations_with_unknown_cost"], 1);
    assert_eq!(m["unknown_cost_attempts"], 1);
    assert_eq!(m["attempts_missing_usage"], 1);
    assert_eq!(m["measured_attempts"], 2);
    assert_eq!(m["estimated_attempts"], 1);
    assert_eq!(m["first_output_avg_ms"], 180.0);
    assert_eq!(m["end_to_end_avg_ms"], 870.0 / 3.0);
    let estimated = m["estimated_cost_usd"].as_f64().unwrap();
    let per_completion = m["known_cost_per_completed_usd"].as_f64().unwrap();
    assert!(estimated > 0.0);
    assert!((per_completion - (0.03 + estimated) / 2.0).abs() < 1e-9);
    assert_eq!(report["groups"][0]["key"], "v2");
    assert_eq!(
        report["groups"][0]["sample_traces"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        report["groups"][0]["sample_traces"][1],
        json!({"tenant_id": "acme", "trace_id": "trace-b1"})
    );
    assert!(!report.to_string().contains("sensitive content"));

    let (status, _) = app
        .get(VIEWER_U1, "/v1/llm/operation-metrics?tenant=other")
        .await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn llm_operation_metrics_reject_invalid_windows() {
    let app = App::spawn().await;
    for query in [
        "from_ms=-1&to_ms=1",
        "from_ms=20&to_ms=10",
        "from_ms=0&to_ms=2592000001",
        "from_ms=9223372036854775806&to_ms=9223372036854775807",
    ] {
        let (status, body) = app
            .get(ADMIN, &format!("/v1/llm/operation-metrics?{query}"))
            .await;
        assert_eq!(status, 400);
        assert_eq!(body["error"], "invalid_window");
    }
}

#[tokio::test]
async fn eval_totals_cover_the_full_window_and_enforce_scope() {
    let app = App::spawn().await;
    for i in 0..320 {
        let attrs = if i < 250 {
            serde_json::json!({"pass":true})
        } else if i < 300 {
            serde_json::json!({"outcome":"fail"})
        } else {
            serde_json::json!({"score":0.6})
        };
        app.store
            .seed(
                "acme",
                "eval",
                serde_json::json!({"name":"qa","attributes":attrs}),
            )
            .await;
    }
    app.store
        .seed(
            "other",
            "eval",
            serde_json::json!({"attributes":{"outcome":"error"}}),
        )
        .await;
    let now = chrono::Utc::now().timestamp_millis();
    let path = format!("/v1/llm/evals?from_ms={}&to_ms={}", now - 60000, now + 1000);
    for key in [QUERY, VIEWER_U1] {
        let (code, data) = app.get(key, &path).await;
        assert_eq!(code, 200);
        assert_eq!(
            data,
            serde_json::json!({"passed":250,"failed":50,"unscored":20,"errors":0})
        );
        assert_eq!(app.get(key, &format!("{path}&tenant=other")).await.0, 403);
    }
    assert_eq!(app.get(ADMIN, &path).await.1["errors"], 1);
    assert_eq!(
        app.get(ADMIN, &format!("{path}&suite=missing")).await.1["passed"],
        0
    );
}

#[tokio::test]
async fn a_release_is_stored_only_when_it_is_whole() {
    use serde_json::json;
    let app = App::spawn().await;
    let sha = "ab".repeat(20);
    let whole = json!({ "service": "web", "version": "1.0", "commit_sha": sha });
    let with = |key: &str, value: &str| {
        let mut body = whole.clone();
        body[key] = json!(value);
        body
    };

    let (code, body) = app.post(QUERY, "/v2/releases", whole.clone()).await;
    assert_eq!((code, &body["tenant"]), (201, &json!("acme")));
    for bad in [
        json!({}),
        with("commit_sha", "abc1234"),
        with("service", "  "),
        with("version", "1\n2"),
        with("path_prefix", "../other"),
        with("path_prefix", "/etc"),
        with("build_root", "build"),
    ] {
        let (code, _) = app.post(QUERY, "/v2/releases", bad.clone()).await;
        assert_eq!(code, 400, "{bad}");
    }
    let cases = [("nope", 401), (VIEWER_U1, 403), (ADMIN, 400)];
    for (key, want) in cases {
        assert_eq!(app.post(key, "/v2/releases", whole.clone()).await.0, want);
    }
    let other = with("tenant_id", "other");
    assert_eq!(app.post(QUERY, "/v2/releases", other).await.0, 403);
    // Source maps are still not stored, and the answer says so.
    let (code, _) = app.post(ADMIN, "/v2/releases/v1/files", json!({})).await;
    assert_eq!(code, 501);
}

#[tokio::test]
async fn file_evidence_answers_in_its_contract_and_keeps_tenants_apart() {
    let app = App::spawn().await;
    let path = "/v1/files/evidence?service=web&from_ms=1&to_ms=9";
    let (code, body) = app.get(QUERY, path).await;
    assert_eq!(code, 200);
    assert_eq!(
        body,
        serde_json::json!({
            "contract": "file-evidence/1", "service": "web", "from_ms": 1, "to_ms": 9,
            "coverage": { "errors_total": 0, "errors_mapped": 0, "errors_without_commit": 0, "errors_not_examined": 0 },
            "files": [],
        })
    );
    assert_eq!(app.get(VIEWER_U1, path).await.0, 200, "it names no person");
    assert_eq!(app.get("nope", path).await.0, 401);
    assert_eq!(app.get(ADMIN, path).await.0, 400, "operators name a tenant");
    let other = format!("{path}&tenant_id=other");
    assert_eq!(app.get(QUERY, &other).await.0, 403);
    for bad in ["", "?service=", "?service=web&from_ms=9&to_ms=9"] {
        let (code, _) = app.get(QUERY, &format!("/v1/files/evidence{bad}")).await;
        assert_eq!(code, 400, "{bad}");
    }
}

#[tokio::test]
async fn aggregate_without_from_ms_counts_the_default_window_and_says_so() {
    use serde_json::json;
    let app = App::spawn().await;
    let week_ms = 7 * 86_400_000_i64;

    let before = chrono::Utc::now().timestamp_millis();
    let (status, body) = app
        .post(ADMIN, "/v1/admin/aggregate", json!({ "group_by": "kind" }))
        .await;
    let after = chrono::Utc::now().timestamp_millis();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["window"]["defaulted"], true);
    assert!(body["window"]["to_ms"].is_null());
    let from = body["window"]["from_ms"].as_i64().unwrap();
    assert!((before - week_ms..=after - week_ms).contains(&from));
    // The bound must reach the store, since that is what keeps the scan small.
    let seen = app.store.last_aggregate_query().await.unwrap();
    assert_eq!(seen.from_ms, Some(from));

    // An explicit window is passed through untouched, however wide.
    let (status, body) = app
        .post(
            ADMIN,
            "/v1/admin/aggregate",
            json!({ "group_by": "day", "from_ms": 1, "to_ms": 2 }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["window"],
        json!({ "from_ms": 1, "to_ms": 2, "defaulted": false })
    );
    let seen = app.store.last_aggregate_query().await.unwrap();
    assert_eq!((seen.from_ms, seen.to_ms), (Some(1), Some(2)));

    // A tenant key gets the same default, still scoped to its own tenant.
    let (status, body) = app
        .post(QUERY, "/v1/admin/aggregate", json!({ "group_by": "kind" }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["window"]["defaulted"], true);
    let seen = app.store.last_aggregate_query().await.unwrap();
    assert_eq!(seen.tenant_id.as_deref(), Some("acme"));
    assert!(seen.from_ms.is_some());
}

#[tokio::test]
async fn report_only_drops_automatic_events_and_keeps_everything_else() {
    use serde_json::json;
    let app = App::spawn().await;
    for (id, kind, name) in [
        ("read", "event", "read"),
        ("uptime", "event", "uptime.check"),
        ("leave", "event", "$PageLeave"),
        ("log", "log", "uptime.check"),
    ] {
        app.store
            .seed(
                "acme",
                kind,
                json!({ "signal_id": id, "kind": kind, "name": name }),
            )
            .await;
    }
    let ids = |body: &serde_json::Value| {
        let mut ids: Vec<String> = body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["signal_id"].as_str().unwrap().to_string())
            .collect();
        ids.sort();
        ids
    };

    // The default is the raw stream, so diagnostics still see every signal.
    let (status, body) = app.post(QUERY, "/v1/admin/query", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(ids(&body), ["leave", "log", "read", "uptime"]);

    // Automatic event names match case-insensitively. A log that shares a name
    // with one is not an event, so it stays.
    let (status, body) = app
        .post(QUERY, "/v1/admin/query", json!({ "report_only": true }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(ids(&body), ["log", "read"]);

    // The flag reaches the store on aggregates too.
    let (status, _) = app
        .post(
            QUERY,
            "/v1/admin/aggregate",
            json!({ "group_by": "name", "report_only": true }),
        )
        .await;
    assert_eq!(status, 200);
    assert!(app.store.last_aggregate_query().await.unwrap().report_only);
}

#[tokio::test]
async fn the_architecture_is_for_admins_and_empty_is_not_healthy() {
    let app = App::spawn().await;
    let (code, body) = app.get(QUERY, "/v1/architecture?from_ms=1&to_ms=9").await;
    assert_eq!(code, 200);
    assert_eq!(
        body,
        serde_json::json!({
            "contract": "architecture/1", "from_ms": 1, "to_ms": 9,
            "providers": [], "nodes": [], "links": [], "changes": [],
        })
    );
    assert_eq!(app.get(VIEWER_U1, "/v1/architecture").await.0, 403);
    assert_eq!(app.get("nope", "/v1/architecture").await.0, 401);
    assert_eq!(app.get(ADMIN, "/v1/architecture").await.0, 400);
    let (code, _) = app.get(QUERY, "/v1/architecture?from_ms=9&to_ms=9").await;
    assert_eq!(code, 400);
}
