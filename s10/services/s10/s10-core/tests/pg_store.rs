//! `PostgresRawStore` against a real Postgres.
//!
//! Most of s10's analytics live in SQL, which unit tests and the in-memory
//! store can't check. These tests can.
//!
//! Set `S10_TEST_DATABASE_URL` to a server you can create databases on, e.g.
//!
//!     S10_TEST_DATABASE_URL=postgres://localhost/postgres cargo test -p s10-core --test pg_store
//!
//! Each test makes its own throwaway database, runs the migrations, and drops
//! it afterwards. Without the variable the tests print a note and pass, so
//! `cargo test` still works on a laptop with no Postgres.

use chrono::{TimeZone, Utc};
use s10_core::pg_store::{run_migrations, PostgresRawStore};
use s10_core::raw_row::RawEnvelopeRow;
use s10_core::store::{RawStore, TimeBucket};
use serde_json::json;
use sqlx::{Connection, PgConnection};

/// A fresh database for one test. Dropped when `cleanup` is called.
struct TestDb {
    admin_url: String,
    name: String,
    store: PostgresRawStore,
}

impl TestDb {
    async fn new() -> Option<Self> {
        let Ok(admin_url) = std::env::var("S10_TEST_DATABASE_URL") else {
            eprintln!("skipping: set S10_TEST_DATABASE_URL to run Postgres tests");
            return None;
        };
        let name = format!("s10_test_{}", uuid::Uuid::new_v4().simple());
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("connect admin");
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&mut admin)
            .await
            .expect("create test database");

        let url = with_database(&admin_url, &name);
        let store = PostgresRawStore::connect(&url)
            .await
            .expect("connect test db");
        run_migrations(store.pool()).await.expect("migrations");
        Some(Self {
            admin_url,
            name,
            store,
        })
    }

    async fn cleanup(self) {
        self.store.pool().close().await;
        let mut admin = PgConnection::connect(&self.admin_url).await.unwrap();
        sqlx::query(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            self.name
        ))
        .execute(&mut admin)
        .await
        .unwrap();
    }
}

/// Swap the database name in a `postgres://.../dbname?params` URL.
fn with_database(url: &str, db: &str) -> String {
    let (base, query) = url
        .split_once('?')
        .map_or((url, None), |(b, q)| (b, Some(q)));
    let base = base.rsplit_once('/').map_or(base, |(b, _)| b);
    match query {
        Some(q) => format!("{base}/{db}?{q}"),
        None => format!("{base}/{db}"),
    }
}

/// 2026-10-01 00:00 UTC, plus `minutes`.
fn at(minutes: i64) -> i64 {
    Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0)
        .unwrap()
        .timestamp_millis()
        + minutes * 60_000
}

fn row(
    tenant: &str,
    signal_id: &str,
    kind: &str,
    ingested_at_ms: i64,
    envelope: serde_json::Value,
) -> RawEnvelopeRow {
    RawEnvelopeRow {
        tenant_id: tenant.to_string(),
        ingested_at_ms,
        signal_id: signal_id.to_string(),
        kind: kind.to_string(),
        envelope: envelope.to_string(),
        source: "own".to_string(),
        source_event_id: String::new(),
        received_via: "sdk".to_string(),
    }
}

/// An `event` signal named `name` from user `uid`.
async fn event(db: &TestDb, id: &str, uid: &str, name: &str, minutes: i64) {
    let env =
        json!({"signal_id": id, "kind": "event", "name": name, "identity": {"distinct_id": uid}});
    db.store
        .insert_raw(&row("acme", id, "event", at(minutes), env))
        .await
        .unwrap();
}

#[tokio::test]
async fn migrations_can_run_twice() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    // Every deploy runs them again on boot; the second run must be a no-op.
    run_migrations(db.store.pool()).await.unwrap();
    db.cleanup().await;
}

/// Record a migration as applied, the way another release would have.
async fn pretend_applied(db: &TestDb, version: i64) {
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES ($1, 'other release', true, '\\x00', 0)",
    )
    .bind(version)
    .execute(db.store.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn an_older_image_starts_on_a_newer_database() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    pretend_applied(&db, 9_999).await;
    run_migrations(db.store.pool()).await.unwrap();
    db.cleanup().await;
}

#[tokio::test]
async fn a_gap_in_known_migrations_is_still_an_error() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    pretend_applied(&db, 0).await;
    pretend_applied(&db, 9_999).await;
    let error = run_migrations(db.store.pool()).await.unwrap_err();
    assert!(format!("{error:#}").contains("migration 0"), "{error:#}");
    db.cleanup().await;
}

#[tokio::test]
async fn inserts_are_deduplicated() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let env = json!({"name": "x"});

    // Same (tenant, signal_id) twice → one row.
    db.store
        .insert_raw(&row("acme", "s1", "event", at(0), env.clone()))
        .await
        .unwrap();
    db.store
        .insert_raw(&row("acme", "s1", "event", at(1), env.clone()))
        .await
        .unwrap();

    // Same (tenant, source, source_event_id) under new signal ids → one row.
    for id in ["s2", "s3"] {
        let mut r = row("acme", id, "event", at(2), env.clone());
        r.source = "stripe".into();
        r.source_event_id = "evt_1".into();
        db.store.insert_raw(&r).await.unwrap();
    }

    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM raw_envelopes")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
    db.cleanup().await;
}

#[tokio::test]
async fn get_envelope_respects_tenant_scope() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    db.store
        .insert_raw(&row(
            "acme",
            "s1",
            "event",
            at(0),
            json!({"name": "secret"}),
        ))
        .await
        .unwrap();

    assert!(db
        .store
        .get_envelope(Some("acme"), "s1")
        .await
        .unwrap()
        .is_some());
    assert!(db
        .store
        .get_envelope(Some("other"), "s1")
        .await
        .unwrap()
        .is_none());
    assert!(db.store.get_envelope(None, "s1").await.unwrap().is_some());
    db.cleanup().await;
}

#[tokio::test]
async fn timeseries_buckets_by_the_requested_granularity() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    // Three signups across two hours of one day, plus noise.
    event(&db, "a", "u1", "signup", 5).await;
    event(&db, "b", "u2", "signup", 50).await;
    event(&db, "c", "u3", "signup", 70).await;
    event(&db, "d", "u4", "page_view", 10).await;

    let (from, to) = (at(0), at(24 * 60));
    let hourly = db
        .store
        .timeseries("acme", from, to, Some("signup"), TimeBucket::Hour)
        .await
        .unwrap();
    assert_eq!(hourly, vec![(at(0), 2), (at(60), 1)]);

    let daily = db
        .store
        .timeseries("acme", from, to, Some("signup"), TimeBucket::Day)
        .await
        .unwrap();
    assert_eq!(daily, vec![(at(0), 3)]);

    let all_events = db
        .store
        .timeseries("acme", from, to, None, TimeBucket::Day)
        .await
        .unwrap();
    assert_eq!(all_events, vec![(at(0), 4)]);
    db.cleanup().await;
}

#[tokio::test]
async fn funnel_counts_users_who_finish_each_step_in_order() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    // u1: view → cart → buy. u2: view → cart. u3: cart before view (doesn't count).
    event(&db, "1", "u1", "view", 0).await;
    event(&db, "2", "u1", "cart", 1).await;
    event(&db, "3", "u1", "buy", 2).await;
    event(&db, "4", "u2", "view", 0).await;
    event(&db, "5", "u2", "cart", 3).await;
    event(&db, "6", "u3", "cart", 0).await;
    event(&db, "7", "u3", "view", 1).await;

    let steps: Vec<String> = ["view", "cart", "buy"].map(String::from).to_vec();
    let counts = db
        .store
        .funnel("acme", &steps, 24, at(-60), at(60))
        .await
        .unwrap();
    assert_eq!(counts, vec![3, 2, 1]);
    for (id, minute, data) in [
        (
            "p1",
            -1,
            json!({"context":{"current_url":"https://site.test/pricing?key=hidden"},"identity":{"distinct_id":"u1"}}),
        ),
        (
            "p2",
            4,
            json!({"context":{"pathname":"/pricing#section"},"identity":{"distinct_id":"u2"}}),
        ),
        ("p3", 0, json!({"context":{"pathname":"/pricing"}})),
        (
            "p4",
            0,
            json!({"name":"/pricing","identity":{"anonymous_id":"u1"}}),
        ),
    ] {
        db.store
            .insert_raw(&row("acme", id, "page", at(minute), data))
            .await
            .unwrap();
    }
    event(&db, "collision", "u3", "page:/pricing", -5).await;
    let counts = db
        .store
        .funnel(
            "acme",
            &["page:/pricing".into(), "cart".into(), "buy".into()],
            24,
            at(-60),
            at(60),
        )
        .await
        .unwrap();
    assert_eq!(counts, vec![3, 1, 1]);
    let paths = db
        .store
        .breakdown(
            "acme",
            "page",
            "page_path",
            s10_core::store::BreakdownMeasure::Uniques,
            at(-60),
            at(60),
            10,
        )
        .await
        .unwrap();
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].key, "/pricing");
    assert_eq!(paths[0].count, 3);
    db.cleanup().await;
}

#[tokio::test]
async fn funnel_repeated_step_needs_a_second_event() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    // u1 viewed twice, u2 once. "view,view" should convert 1 of 2, not 2 of 2.
    event(&db, "1", "u1", "view", 0).await;
    event(&db, "2", "u1", "view", 5).await;
    event(&db, "3", "u2", "view", 0).await;

    let steps: Vec<String> = ["view", "view"].map(String::from).to_vec();
    let counts = db
        .store
        .funnel("acme", &steps, 24, at(-60), at(60))
        .await
        .unwrap();
    assert_eq!(counts, vec![2, 1]);
    db.cleanup().await;
}

#[tokio::test]
async fn issues_group_by_fingerprint_and_show_the_verdict() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    for (id, uid, minute) in [("b1", "u1", 0), ("b2", "u2", 1), ("b3", "u1", 2)] {
        let env = json!({
            "signal_id": id, "kind": "bug", "name": "TypeError",
            "identity": {"distinct_id": uid},
            "bug": {"fingerprint": "fp-1"},
        });
        db.store
            .insert_raw(&row("acme", id, "bug", at(minute), env))
            .await
            .unwrap();
    }
    db.store
        .upsert_issue_state("acme", "fp-1", "resolved")
        .await
        .unwrap();

    let issues = db.store.issues("acme", at(-60), at(60), 10).await.unwrap();
    assert_eq!(issues.len(), 1);
    let issue = &issues[0];
    assert_eq!(issue.fingerprint, "fp-1");
    assert_eq!(issue.count, 3);
    assert_eq!(issue.affected_users, 2);
    assert_eq!(issue.latest_signal_id, "b3");
    assert_eq!(issue.status, "resolved");
    db.cleanup().await;
}

#[tokio::test]
async fn nul_characters_do_not_make_the_insert_fail() {
    // Postgres jsonb rejects `\u0000`. A client sending one must not be able
    // to make its own (or anyone's) writes fail.
    let Some(db) = TestDb::new().await else {
        return;
    };
    let env = json!({"name": "a\u{0000}b", "body": {"k\u{0000}": "v\u{0000}"}});
    db.store
        .insert_raw(&row("acme", "nul", "event", at(0), env))
        .await
        .unwrap();
    let got = db
        .store
        .get_envelope(Some("acme"), "nul")
        .await
        .unwrap()
        .unwrap();
    assert!(got["name"].as_str().unwrap().starts_with('a'));
    db.cleanup().await;
}

#[tokio::test]
async fn hostile_strings_in_filters_are_just_data() {
    // Breakdown and attribute filters take caller text. It must be bound,
    // never spliced into SQL.
    let Some(db) = TestDb::new().await else {
        return;
    };
    event(&db, "1", "u1", "signup", 0).await;
    let evil = "x'); DROP TABLE raw_envelopes; --";
    let _ = db
        .store
        .breakdown(
            "acme",
            "event",
            evil,
            Default::default(),
            at(-60),
            at(60),
            10,
        )
        .await;
    let _ = db
        .store
        .timeseries("acme", at(-60), at(60), Some(evil), TimeBucket::Hour)
        .await;
    let q = s10_core::store::EnvelopeQuery {
        tenant_id: Some("acme".into()),
        attribute_filters: vec![
            (format!("attributes.{evil}"), evil.into()),
            ("name".into(), evil.into()),
        ],
        limit: 10,
        ..Default::default()
    };
    let _ = db.store.query_envelopes(&q).await;
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM raw_envelopes")
        .fetch_one(db.store.pool())
        .await
        .expect("table still exists");
    assert_eq!(count, 1);
    db.cleanup().await;
}

#[tokio::test]
async fn notify_cursor_starts_empty_then_round_trips() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let s = &db.store;
    assert_eq!(s.get_notify_cursor("sms-bugs:t").await.unwrap(), None);
    s.set_notify_cursor("sms-bugs:t", 1_000).await.unwrap();
    s.set_notify_cursor("sms-bugs:t", 2_000).await.unwrap();
    s.set_notify_cursor("sms-bugs:other", 5).await.unwrap();
    assert_eq!(
        s.get_notify_cursor("sms-bugs:t").await.unwrap(),
        Some(2_000)
    );
    assert_eq!(
        s.get_notify_cursor("sms-bugs:other").await.unwrap(),
        Some(5)
    );
    db.cleanup().await;
}

#[tokio::test]
async fn classified_generation_failures_group_across_requests_and_keep_release_occurrences() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let now = Utc::now().timestamp_millis();
    let emit = |id: &str, operation: &str, release: &str, outcome: &str, reason: &str, at| {
        row(
            "acme",
            id,
            "span",
            at,
            json!({
                "name": "ai.generation",
                "resource": { "service_name": "studio", "service_version": release },
                "attributes": {
                    "ai.operation": operation,
                    "ai.outcome": outcome,
                    "ai.failure.reason": reason,
                    "request.id": id,
                },
            }),
        )
    };
    for i in 0..100 {
        db.store
            .insert_raw(&emit(
                &format!("request-{i:03}"),
                "compose",
                "v2",
                "failure",
                "tool_schema",
                now - 1000 + i,
            ))
            .await
            .unwrap();
    }
    let single_issue = db
        .store
        .issues("acme", now - 2000, now + 1, 25)
        .await
        .unwrap();
    assert_eq!(single_issue.len(), 1);
    assert_eq!(single_issue[0].count, 100);

    for (id, release, outcome, reason) in [
        ("billing", "v2", "failure", "billing"),
        ("isolated", "v1", "failure", "tool_schema"),
        ("retry", "v2", "retry", "tool_schema"),
        ("success", "v2", "success", ""),
    ] {
        db.store
            .insert_raw(&emit(id, "compose", release, outcome, reason, now))
            .await
            .unwrap();
    }
    let issues = db
        .store
        .issues("acme", now - 2000, now + 1, 25)
        .await
        .unwrap();
    assert_eq!(issues.len(), 2);
    let issue = issues
        .iter()
        .find(|issue| issue.title.ends_with("tool_schema"))
        .unwrap();
    assert_eq!(
        (issue.count, issue.latest_signal_id.as_str()),
        (101, "isolated")
    );

    let attempts = db
        .store
        .query_envelopes(&s10_core::store::EnvelopeQuery {
            tenant_id: Some("acme".into()),
            kind: Some("span".into()),
            attribute_filters: vec![
                ("ai_issue_fingerprint".into(), issue.fingerprint.clone()),
                ("resource.service_version".into(), "v2".into()),
            ],
            limit: 110,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(attempts.len(), 100);

    let cohorts = db
        .store
        .ai_release_cohorts("acme", now - 2000, now + 1, 20)
        .await
        .unwrap();
    assert_eq!(cohorts.len(), 1);
    assert_eq!(
        (
            cohorts[0].release.as_str(),
            cohorts[0].attempts,
            cohorts[0].failures
        ),
        ("v2", 102, 101)
    );

    db.store
        .upsert_issue_state("acme", &issue.fingerprint, "resolved")
        .await
        .unwrap();
    let resolved = db
        .store
        .issues("acme", now - 2000, now + 1, 25)
        .await
        .unwrap();
    let resolved_issue = resolved
        .iter()
        .find(|row| row.fingerprint == issue.fingerprint)
        .unwrap();
    assert_eq!(resolved_issue.status, "resolved");
    let recurrence_ms = resolved_issue.status_updated_ms.max(now) + 1;
    db.store
        .insert_raw(&emit(
            "recurrence",
            "compose",
            "v3",
            "failure",
            "tool_schema",
            recurrence_ms,
        ))
        .await
        .unwrap();
    let issues = db
        .store
        .issues("acme", now - 2000, recurrence_ms + 1, 25)
        .await
        .unwrap();
    assert_eq!(issues[0].fingerprint, issue.fingerprint);
    assert!(issues[0].last_seen_ms > issues[0].status_updated_ms);
    assert_eq!(issues[1].status, "open");
    db.cleanup().await;
}

#[tokio::test]
async fn operation_signals_are_scoped_to_linked_generations_in_the_window() {
    use s10_core::llm_operations::{report, OperationDimension};
    use s10_core::store::EnvelopeQuery;

    let Some(db) = TestDb::new().await else {
        return;
    };
    let linked = json!({
        "name": "ai.generation",
        "attributes": {"ai.operation_id": "shared", "ai.attempt": 1, "ai.outcome": "success"},
        "resource": {"service_name": "generator"},
        "measurements": {"cost_usd": 0.02, "input_tokens": 1, "output_tokens": 0},
        "trace_context": {"trace_id": "trace-a"}
    });
    for (tenant, id, minute, env) in [
        ("acme", "a", 1, linked.clone()),
        ("acme", "a", 1, linked.clone()),
        ("other", "a", 1, linked.clone()),
        ("acme", "b", 2, linked.clone()),
        ("acme", "c", 1, json!({"name": "ai.generation"})),
        (
            "acme",
            "d",
            1,
            json!({"name": "other.span", "attributes": linked["attributes"]}),
        ),
    ] {
        db.store
            .insert_raw(&row(tenant, id, "span", at(minute), env))
            .await
            .unwrap();
    }
    let rows = db
        .store
        .operation_signals(&EnvelopeQuery {
            tenant_id: Some("acme".into()),
            kind: Some("span".into()),
            name: Some("ai.generation".into()),
            from_ms: Some(at(1)),
            to_ms: Some(at(2)),
            ..Default::default()
        })
        .await
        .unwrap();
    let data = serde_json::to_value(report(rows, OperationDimension::Service)).unwrap();
    db.cleanup().await;

    assert_eq!(data["totals"]["operations"], 1);
    assert_eq!(data["totals"]["attempts"], 1);
    assert_eq!(data["totals"]["known_cost_per_completed_usd"], 0.02);
    assert_eq!(data["groups"][0]["key"], "generator");
    assert_eq!(
        data["groups"][0]["sample_traces"][0],
        json!({"tenant_id": "acme", "trace_id": "trace-a"})
    );
}

#[tokio::test]
async fn production_issues_filter_environment_and_verdict_before_limit() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    for (id, tenant, env, minute) in [
        ("prod", "acme", " Production ", 1),
        ("stage", "acme", "staging", 2),
        ("unknown", "acme", "", 3),
        ("other", "other", "prod", 4),
    ] {
        db.store
            .insert_raw(&row(
                tenant,
                id,
                "bug",
                at(minute),
                json!({
                    "name": "shared",
                    "resource": { "environment": env },
                    "identity": { "distinct_id": id },
                }),
            ))
            .await
            .unwrap();
    }
    for i in 0..100 {
        let id = format!("ignored-{i}");
        db.store
            .insert_raw(&row(
                "acme",
                &id,
                "bug",
                at(10 + i),
                json!({
                    "name": id, "resource": {"environment": "prod"}
                }),
            ))
            .await
            .unwrap();
        db.store
            .upsert_issue_state("acme", &id, "ignored")
            .await
            .unwrap();
    }
    let issues = db
        .store
        .production_issues(&["acme".into(), "other".into()], at(0), at(120), 2)
        .await
        .unwrap();
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].0, "other");
    assert_eq!(issues[1].0, "acme");
    assert_eq!(issues[1].1.latest_signal_id, "prod");
    assert_eq!(issues[1].1.count, 1);
    assert_eq!(issues[1].1.affected_users, 1);
    assert_eq!(issues[1].2, "bug");
    let volumes = db.store.tenant_daily_volume(at(0), at(120)).await.unwrap();
    assert!(volumes.contains(&("acme".into(), at(0) / 86_400_000, 103)));
    assert!(volumes.contains(&("other".into(), at(0) / 86_400_000, 1)));
    db.cleanup().await;
}

#[tokio::test]
async fn stickiness_uses_utc_and_two_projections_of_the_same_activity() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    for (id, user, minute) in [
        ("a", "ada", 1380),
        ("b", "ada", 1381),
        ("c", "ada", 1441),
        ("d", "bo", 1442),
    ] {
        db.store
            .insert_raw(&row(
                "acme",
                id,
                "event",
                at(minute),
                json!({
                    "name": "view", "identity": {"distinct_id": user}
                }),
            ))
            .await
            .unwrap();
    }
    let result = db
        .store
        .stickiness(&s10_core::store::StickinessQuery {
            tenant: "acme",
            from_ms: at(720),
            to_ms: at(2160),
            event: Some("view"),
            granularity: "day",
        })
        .await
        .unwrap();
    assert_eq!(result.histogram, vec![(1, 1), (2, 1)]);
    assert_eq!(result.period_active, vec![(at(0), 1), (at(1440), 2)]);
    db.cleanup().await;
}

#[tokio::test]
async fn eval_summary_includes_all_matching_rows() {
    use s10_core::store::{EvalSummary, EvalWindow};
    let Some(db) = TestDb::new().await else {
        return;
    };
    for i in 0..321 {
        let pass = if i < 250 {
            json!(true)
        } else if i < 300 {
            json!("false")
        } else {
            json!(null)
        };
        let env = json!({"name":"qa","resource":{"service_version":"42"},"attributes":{"ai.operation":"chat","pass":pass}});
        db.store
            .insert_raw(&row("acme", &i.to_string(), "eval", at(i), env))
            .await
            .unwrap();
    }
    let mut q = EvalWindow {
        tenant: Some("acme".into()),
        suite: Some("qa".into()),
        operation: Some("chat".into()),
        release: Some("42".into()),
        from_ms: at(0),
        to_ms: at(320),
    };
    assert_eq!(
        db.store.eval_summary(&q).await.unwrap(),
        EvalSummary {
            passed: 250,
            failed: 50,
            unscored: 20,
            errors: 0
        }
    );
    let extra = json!({"name":"qa","resource":{"service_version":"42"},
        "attributes":{"ai.operation":"chat","pass":true,"outcome":"error"}});
    db.store
        .insert_raw(&row("acme", "error", "eval", at(0), extra))
        .await
        .unwrap();
    let summary = db.store.eval_summary(&q).await.unwrap();
    assert_eq!((summary.passed, summary.errors), (250, 1));
    q.suite = Some("other".into());
    assert_eq!(
        db.store.eval_summary(&q).await.unwrap(),
        EvalSummary::default()
    );
    q.suite = Some("qa".into());
    q.operation = Some("other".into());
    assert_eq!(
        db.store.eval_summary(&q).await.unwrap(),
        EvalSummary::default()
    );
    q.operation = Some("chat".into());
    q.release = Some("41".into());
    assert_eq!(
        db.store.eval_summary(&q).await.unwrap(),
        EvalSummary::default()
    );
    db.cleanup().await;
}

#[tokio::test]
async fn replay_resumes_without_crossing_tenants_or_counting_conflicts() {
    use s10_core::replay::{authorize, restore};
    let keys = [("acme".to_string(), "key".to_string())].into();
    assert!(authorize("acme", "key", &keys).is_ok());
    assert!(authorize("other", "key", &keys).is_err());
    let Some(db) = TestDb::new().await else {
        return;
    };
    let record = |id: &str, tenant: &str, name: &str| {
        format!(
            "{}\n",
            json!({
                "schema_version":"s10/2","kind":"event","signal_id":id,"tenant_id":tenant,
                "name":name,"occurred_at":"2026-10-01T00:00:00Z","ingested_at":"2026-10-01T00:00:01Z"
            })
        )
    };
    let a = "01HWZXBSC00000000000000000";
    let b = "01HWZXBSC00000000000000001";
    let first = record(a, "acme", "first");
    let second = record(b, "acme", "second");
    let retry = first.replace("00:00:01Z", "00:00:02Z");
    let partial = format!("{first}{}", &second[..12]);
    let report = restore(&db.store, "acme", partial.as_bytes())
        .await
        .unwrap();
    assert_eq!((report.verified, report.rejected), (1, 1));
    let full = format!(
        "{first}{retry}{second}{}{}{{}}\n",
        record(a, "other", "wrong"),
        record(a, "acme", "conflict")
    );
    let report = restore(&db.store, "acme", full.as_bytes()).await.unwrap();
    assert_eq!(
        (report.verified, report.rejected, report.unsupported),
        (3, 2, 1)
    );
    assert!(db
        .store
        .get_envelope(Some("other"), a)
        .await
        .unwrap()
        .is_none());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM raw_envelopes")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
    db.cleanup().await;
}

#[tokio::test]
async fn reports_remove_noise_before_limits_and_preserve_raw_diagnostics() {
    use s10_core::store::{BreakdownMeasure, EnvelopeQuery, GroupBy, RetentionQuery};
    let Some(db) = TestDb::new().await else {
        return;
    };
    for (i, name) in [
        "$pageleave",
        "posthog.$pageleave",
        "$autocapture",
        "flag.evaluated",
        "uptime.check",
        "pageleave",
        "web_vitals",
    ]
    .iter()
    .enumerate()
    {
        event(&db, &format!("noise{i}"), "a", name, 1440 + i as i64).await;
    }
    event(&db, "enter", "a", "read", 1).await;
    event(&db, "enter2", "b", "read", 1).await;
    event(&db, "return", "b", "buy", 1450).await;
    for (id, name, minute) in [("anon", "read", 2), ("anon2", "buy", 1451)] {
        db.store
            .insert_raw(&row(
                "acme",
                id,
                "event",
                at(minute),
                json!({"name":name,"identity":{"anonymous_id":"a"}}),
            ))
            .await
            .unwrap();
    }
    let q = EnvelopeQuery {
        tenant_id: Some("acme".into()),
        report_only: true,
        limit: 1,
        ..Default::default()
    };
    let top = db
        .store
        .aggregate_envelopes(&q, GroupBy::Name)
        .await
        .unwrap();
    assert_eq!((top[0].key.as_str(), top[0].count), ("read", 3));
    let raw = db
        .store
        .query_envelopes(&EnvelopeQuery {
            report_only: false,
            limit: 100,
            ..q
        })
        .await
        .unwrap();
    assert_eq!(raw.len(), 12);
    let groups = db
        .store
        .breakdown(
            "acme",
            "event",
            "name",
            BreakdownMeasure::Uniques,
            at(0),
            at(3000),
            10,
        )
        .await
        .unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].count, 3);
    // Grouping by kind measures delivery, so automatic events still count.
    let delivered = db
        .store
        .breakdown(
            "acme",
            "event",
            "kind",
            BreakdownMeasure::Events,
            at(0),
            at(3000),
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        (delivered[0].key.as_str(), delivered[0].count),
        ("event", 12)
    );
    // Same answer from the raw envelopes and from the narrow copy.
    for narrow in [false, true] {
        if narrow {
            db.store
                .build_event_identities(at(0), at(3000))
                .await
                .unwrap();
        }
        for return_event in [None, Some("buy")] {
            let cohorts = db
                .store
                .retention(&RetentionQuery {
                    tenant: "acme",
                    cohort_event: "read",
                    return_event,
                    granularity: "day",
                    periods: 3,
                    from_ms: at(0),
                    to_ms: at(3000),
                })
                .await
                .unwrap();
            assert_eq!(cohorts[0].sizes, vec![3, 2, 0], "narrow: {narrow}");
        }
    }
    assert_eq!(
        db.store
            .funnel("acme", &["read".into(), "buy".into()], 48, at(0), at(3000))
            .await
            .unwrap(),
        vec![3, 2]
    );
    db.cleanup().await;
}

#[tokio::test]
async fn event_identities_follow_the_raw_envelopes() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let pool = db.store.pool();
    let ids = || async {
        sqlx::query_scalar::<_, String>("SELECT signal_id FROM event_identities ORDER BY signal_id")
            .fetch_all(pool)
            .await
            .unwrap()
    };
    // Spread over three days, so the copy needs more than one batch.
    event(&db, "old1", "a", "read", 1).await;
    event(&db, "old2", "a", "read", 1500).await;
    event(&db, "old3", "a", "read", 2999).await;
    db.store
        .build_event_identities(at(0), at(3000))
        .await
        .unwrap();
    assert_eq!(ids().await, ["old1", "old2", "old3"]);

    // New events arrive through the trigger. Duplicates, other kinds and
    // events with no identity do not.
    event(&db, "new", "b", "read", 3001).await;
    event(&db, "new", "b", "read", 3001).await;
    for (id, kind, env) in [
        ("log", "log", json!({"identity": {"distinct_id": "b"}})),
        ("nobody", "event", json!({"name": "read"})),
        ("text", "event", json!("not an object")),
    ] {
        db.store
            .insert_raw(&row("acme", id, kind, at(3002), env))
            .await
            .unwrap();
    }
    assert_eq!(ids().await, ["new", "old1", "old2", "old3"]);

    // A second run changes nothing, and deleting an envelope removes its copy.
    db.store
        .build_event_identities(at(0), at(4000))
        .await
        .unwrap();
    sqlx::query("DELETE FROM raw_envelopes WHERE signal_id = 'old1'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(ids().await, ["new", "old2", "old3"]);
    db.cleanup().await;
}

#[tokio::test]
async fn reports_site_paths_sessions_and_fallback() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    for (tenant, id, kind, minute, data) in [
        (
            "acme",
            "a",
            "page",
            1,
            json!({"identity":{"distinct_id":"one","session_id":"private"},"context":{"current_url":"https://example.com/verify?token=secret","referrer":"https://search.test/q?q=secret"}}),
        ),
        (
            "acme",
            "b",
            "page",
            2,
            json!({"identity":{"distinct_id":"one","session_id":"private"},"context":{"pathname":"/article#secret"}}),
        ),
        (
            "acme",
            "c",
            "event",
            3,
            json!({"name":"read","identity":{"session_id":"private"}}),
        ),
        ("acme", "d", "event", 4, json!({"name":"navigation.viewed"})),
        (
            "acme",
            "e",
            "page",
            5,
            json!({"context":{"pathname":"/sitemap.xml"}}),
        ),
        (
            "other",
            "f",
            "event",
            1,
            json!({"name":"navigation.viewed","attributes":{"pathname":"/other"}}),
        ),
    ] {
        db.store
            .insert_raw(&row(tenant, id, kind, at(minute), data))
            .await
            .unwrap();
    }
    let report = db
        .store
        .site_report("acme", at(1), at(5), "read", 60)
        .await
        .unwrap();
    assert_eq!(report["pages"], 2);
    assert_eq!(report["ids"], 1);
    assert_eq!(report["continued"], 1);
    assert_eq!(report["landing"][0]["goals"], 1);
    assert_eq!(report["acquisition"][0]["key"], "search.test");
    assert_eq!(report["navigation"], 0);
    assert!(!report.to_string().contains("private"));
    assert!(!report.to_string().contains("secret"));
    for (id, path) in [
        ("plain", "/sitemap.txt"),
        ("news", "https://example.org/news-sitemap.xml?lang=en"),
        ("post", "/writing-a-sitemap"),
    ] {
        let data = json!({"identity":{"session_id":id},"context":{"current_url":path}});
        db.store
            .insert_raw(&row("acme", id, "page", at(6), data))
            .await
            .unwrap();
    }
    let crawls = db
        .store
        .site_report("acme", at(5), at(7), "read", 60)
        .await
        .unwrap();
    assert_eq!(crawls["traffic"]["bot"]["pages"], 3);
    assert_eq!(crawls["pages"], 1);
    assert_eq!(crawls["sessions"], 1);
    let other = db
        .store
        .site_report("other", at(0), at(6), "read", 60)
        .await
        .unwrap();
    assert_eq!(other["navigation"], 1);
    assert_eq!(other["ids"], 0);
    assert_eq!(other["paths"][0]["key"], "/other");

    for (id, kind, data) in [
        (
            "old",
            "event",
            json!({"name":"navigation.viewed","resource":{"service_name":"agentdds-web"},"attributes":{"page":"pricing"}}),
        ),
        (
            "new",
            "page",
            json!({"name":"$pageview","context":{"pathname":"/pricing"},"identity":{"anonymous_id":"anon","session_id":"visit"}}),
        ),
        ("unrelated", "event", json!({"name":"navigation.viewed"})),
        ("ci", "page", json!({"name":"/__ci-smoke-test"})),
        (
            "check",
            "page",
            json!({"context":{"pathname":"/pricing"},"attributes":{"traffic_type":"test"},"identity":{"anonymous_id":"test","session_id":"check"}}),
        ),
        (
            "done",
            "event",
            json!({"name":"purchase","identity":{"anonymous_id":"test"}}),
        ),
    ] {
        db.store
            .insert_raw(&row("agentdds", id, kind, at(2), data))
            .await
            .unwrap();
    }
    let mixed = db
        .store
        .site_report("agentdds", at(0), at(6), "", 60)
        .await
        .unwrap();
    assert_eq!(mixed["pages"], 2);
    assert_eq!(mixed["legacyPages"], 1);
    assert_eq!(mixed["navigation"], 0);
    assert_eq!(
        mixed["paths"],
        json!([{"key":"/pricing","count":2,"goals":null}])
    );
    assert_eq!(mixed["ids"], 1);
    assert_eq!(mixed["sessions"], 1);
    assert_eq!(mixed["currentPages"], 1);
    assert_eq!(mixed["currentIdentified"], 1);
    assert_eq!(mixed["excludedTests"], 2);
    let q = s10_core::store::EnvelopeQuery {
        tenant_id: Some("agentdds".into()),
        report_only: true,
        kind: Some("page".into()),
        limit: 10,
        ..Default::default()
    };
    let rows = db.store.query_envelopes(&q).await.unwrap();
    assert_eq!(rows.len(), 2);
    let old = rows.iter().find(|r| r.signal_id == "old").unwrap();
    let payload: serde_json::Value = serde_json::from_str(&old.envelope).unwrap();
    assert_eq!(payload["kind"], "page");
    assert_eq!(payload["context"]["pathname"], "/pricing");
    assert!(payload.get("identity").is_none());
    let groups = db
        .store
        .aggregate_envelopes(&q, s10_core::store::GroupBy::Name)
        .await
        .unwrap();
    assert_eq!((groups[0].key.as_str(), groups[0].count), ("$pageview", 2));
    let raw = db
        .store
        .query_envelopes(&s10_core::store::EnvelopeQuery {
            report_only: false,
            ..q
        })
        .await
        .unwrap();
    assert_eq!(raw.len(), 3);
    let steps = vec!["page:/pricing".to_string(), "purchase".to_string()];
    assert_eq!(
        db.store
            .funnel("agentdds", &steps, 24, at(0), at(6))
            .await
            .unwrap(),
        vec![1, 0]
    );

    // A PostHog session may span both the original and normalized shapes.
    for (id, kind, minute, source, payload) in [
        (
            "start",
            "page",
            1,
            "posthog",
            json!({"context":{"pathname":"/verify"},"body":{"$session_id":"original"}}),
        ),
        (
            "continue",
            "page",
            2,
            "posthog",
            json!({"context":{"pathname":"/post"},"identity":{"session_id":"original"},"body":{"$session_id":"ignored"}}),
        ),
        (
            "finish",
            "event",
            3,
            "posthog",
            json!({"name":"read","body":{"$session_id":"original"}}),
        ),
        (
            "other-source",
            "page",
            4,
            "own",
            json!({"body":{"$session_id":"untrusted"}}),
        ),
        (
            "bad",
            "page",
            4,
            "posthog",
            json!({"body":{"$session_id":42}}),
        ),
    ] {
        let mut record = row("blog", id, kind, at(minute), payload);
        record.source = source.into();
        db.store.insert_raw(&record).await.unwrap();
    }
    let blog = db
        .store
        .site_report("blog", at(0), at(6), "read", 60)
        .await
        .unwrap();
    assert_eq!(blog["sessions"], 1);
    assert_eq!(blog["continued"], 1);
    assert_eq!(blog["converted"], 1);
    assert_eq!(blog["sessionGoals"], 1);
    assert_eq!(blog["landing"][0]["goals"], 1);
    assert!(!blog.to_string().contains("original"));
    db.cleanup().await;
}

#[tokio::test]
async fn separates_automation_replays_and_uncertain_visits() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let site = "example";
    for wave in 0..2 {
        for n in 0..5 {
            let id = format!("wave-{wave}-{n}");
            let data = json!({"context":{"pathname":format!("/{}",n%3),"referrer":"$direct"},"identity":{"anonymous_id":id,"session_id":id}});
            db.store
                .insert_raw(&row(
                    site,
                    &id,
                    "page",
                    at(1) + wave * 10000 + n * 120,
                    data,
                ))
                .await
                .unwrap();
        }
    }
    for (id, kind, minute, data) in [
        (
            "bot",
            "page",
            2,
            json!({"context":{"pathname":"/a","user_agent":"Googlebot/1"},"identity":{"session_id":"bot","anonymous_id":"bot"}}),
        ),
        (
            "auto",
            "page",
            2,
            json!({"context":{"pathname":"/a","user_agent":"HeadlessChrome/130"},"identity":{"session_id":"auto","anonymous_id":"auto"}}),
        ),
        (
            "tag",
            "page",
            2,
            json!({"attributes":{"traffic_type":"automation"}}),
        ),
        ("anonymous", "page", 2, json!({"context":{"pathname":"/a"}})),
        (
            "start",
            "page",
            2,
            json!({"context":{"pathname":"/a"},"identity":{"session_id":"s","anonymous_id":"a"}}),
        ),
        (
            "end",
            "page",
            3,
            json!({"context":{"pathname":"/b"},"identity":{"session_id":"s","anonymous_id":"a"}}),
        ),
        (
            "bad",
            "event",
            4,
            json!({"name":"read","identity":{"session_id":"bot","anonymous_id":"bot"}}),
        ),
        (
            "good",
            "event",
            4,
            json!({"name":"read","identity":{"session_id":"s","anonymous_id":"a"}}),
        ),
    ] {
        db.store
            .insert_raw(&row(site, id, kind, at(minute), data))
            .await
            .unwrap();
    }
    for minute in [5, 60] {
        let mut record = row(
            site,
            &format!("vendor{minute}"),
            "page",
            at(minute),
            json!({"body":{"$insert_id":"vendor","$time":at(3)/1000,"$session_id":"external"}}),
        );
        record.source = "posthog".into();
        db.store.insert_raw(&record).await.unwrap();
    }
    let report = db
        .store
        .site_report(site, at(0), at(6), "read", 60)
        .await
        .unwrap();
    for (key, n) in [
        ("likely", 2),
        ("unknown", 2),
        ("bot", 1),
        ("automation", 2),
        ("suspected", 10),
        ("replay", 1),
    ] {
        assert_eq!(report["traffic"][key]["pages"], n, "{key}");
    }
    assert_eq!(report["pages"], 4);
    assert_eq!(report["ids"], 1);
    assert_eq!(report["sessions"], 2);
    assert_eq!(report["goals"], 1);
    let steps = vec!["page:/a".into(), "read".into()];
    assert_eq!(
        db.store
            .funnel(site, &steps, 24, at(0), at(6))
            .await
            .unwrap(),
        vec![1, 1]
    );
    let later = db
        .store
        .site_report(site, at(6), at(100), "read", 60)
        .await
        .unwrap();
    assert_eq!(later["pages"], 0);
    let single = db
        .store
        .site_report(site, at(0), at(1) + 5000, "", 60)
        .await
        .unwrap();
    assert_eq!(single["traffic"]["unknown"]["pages"], 5);
    db.cleanup().await;
}

/// Real errors, stored the way ingest stores them, joined to their files.
#[tokio::test]
async fn errors_reach_the_files_they_passed_through() {
    use s10_core::file_evidence::{build, Coverage, Release};
    let Some(db) = TestDb::new().await else {
        return;
    };
    let sha = "ab".repeat(20);
    let bug = |id: &str, minutes: i64, uid: &str, extra: serde_json::Value| {
        let mut env = json!({
            "signal_id": id, "kind": "bug", "name": "Payment failed for a@b.example",
            "resource": { "service_name": "shop" }, "identity": { "distinct_id": uid },
            "bug": { "fingerprint": "f1", "release": "2.0.0",
                     "stack": "Error\n at retry (/app/src/retry.js:9:1)" },
        });
        for (key, value) in extra.as_object().unwrap() {
            env[key] = value.clone();
        }
        row("acme", id, "bug", at(minutes), env)
    };
    let same = json!({});
    let mut rows = vec![
        // Before the window: this is when the issue began.
        bug(
            "old",
            0,
            "u1",
            json!({ "bug": { "fingerprint": "f1", "release": "shop@1.0.0" } }),
        ),
        bug("a", 60, "u1", same.clone()),
        bug("b", 61, "u1", same.clone()),
        bug("c", 62, "u2", same.clone()),
        // Structured frames win over the text.
        bug(
            "d",
            63,
            "u3",
            json!({ "bug": {
            "fingerprint": "f1", "release": "2.0.0", "stack": "Error\n at x (/app/src/wrong.js:1:1)",
            "frames": [{ "path": "lib/x.js", "in_app": false }, { "path": "src/cart.js", "line": 3 }],
        } }),
        ),
        // A bundle: counted, and not placed.
        bug(
            "e",
            64,
            "u4",
            json!({ "bug": { "fingerprint": "f2",
            "stack": "Error\n at t (https://x.example/_next/static/chunks/1.js:1:9)" } }),
        ),
        // Sentry sends no service. Its release carries the name.
        bug(
            "f",
            65,
            "u5",
            json!({ "resource": null,
            "attributes": { "sentry.release": format!("shop@{sha}") },
            "bug": { "fingerprint": "f3", "release": format!("shop@{sha}"), "stack": "Error\nf@src/tax.py:4:0" } }),
        ),
        // Frames that are not frames fall back to the text.
        bug(
            "g",
            66,
            "u6",
            json!({ "bug": { "fingerprint": "f4", "frames": "x", "stack": "Error\nf@src/tax.py:4:0" } }),
        ),
        bug(
            "h",
            67,
            "u7",
            json!({ "resource": { "service_name": "other" } }),
        ),
    ];
    let mut foreign = bug("i", 68, "u8", same);
    foreign.tenant_id = "rival".into();
    rows.push(foreign);
    for r in &rows {
        db.store.insert_raw(r).await.unwrap();
    }
    let mut release = Release {
        service: "shop".into(),
        version: "1.0.0".into(),
        commit_sha: "cd".repeat(20),
        ..Default::default()
    };
    db.store.upsert_release("acme", &release).await.unwrap();
    release.commit_sha = "ef".repeat(20);
    db.store.upsert_release("acme", &release).await.unwrap();

    let (from, to) = (at(30), at(120));
    let read = db
        .store
        .file_evidence("acme", "shop", from, to)
        .await
        .unwrap();
    let answer = build("shop", from, to, &read);
    assert_eq!(
        answer.coverage,
        Coverage {
            errors_total: 7,
            errors_mapped: 6,
            errors_without_commit: 6,
            errors_not_examined: 0,
        }
    );
    let paths: Vec<_> = answer.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["src/cart.js", "src/retry.js", "src/tax.py"]);

    let retry = &answer.files[1].issues[0];
    assert_eq!((retry.occurrences, retry.users_affected), (3, 3));
    assert_eq!((retry.first_seen_ms, retry.last_seen_ms), (at(0), at(62)));
    assert_eq!(retry.first_release.as_deref(), Some("shop@1.0.0"));
    assert_eq!(
        retry.first_commit,
        Some("ef".repeat(20)),
        "the last record wins"
    );
    assert!(!retry.title.contains("a@b.example"), "{}", retry.title);
    assert_eq!(answer.files[2].issues.len(), 2);
    assert_eq!(answer.files[2].issues[1].first_commit, Some(sha));

    let none = db
        .store
        .file_evidence("acme", "nobody", from, to)
        .await
        .unwrap();
    assert!(build("nobody", from, to, &none).files.is_empty());
    db.cleanup().await;
}

#[tokio::test]
async fn the_architecture_uses_the_newest_snapshot_and_our_own_calls() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let snapshot = |id: &str, tenant: &str, minutes: i64, name: &str| {
        let body = json!({ "provider": "cloudflare", "captured_ms": at(minutes),
            "nodes": [{ "id": format!("domain:{name}"), "kind": "domain", "name": name }] });
        let env = json!({ "kind": "raw", "name": "architecture.snapshot", "body": body });
        row(tenant, id, "raw", at(minutes), env)
    };
    let span = |id: &str, kind: &str, status: &str, attributes: serde_json::Value| {
        let env = json!({ "kind": "span", "name": "GET", "resource": { "service_name": "web" },
            "span": { "start_time": 1, "end_time": 2, "kind": kind, "status": status }, "attributes": attributes });
        row("acme", id, "span", at(5), env)
    };
    let mut broken = snapshot("s4", "acme", 9, "x");
    broken.envelope = json!({ "kind": "raw", "name": "architecture.snapshot",
        "body": { "provider": "broken", "nodes": 5 } })
    .to_string();
    for r in [
        snapshot("s1", "acme", 1, "old.example"),
        snapshot("s2", "acme", 2, "new.example"),
        snapshot("s3", "rival", 3, "theirs.example"),
        broken,
        span(
            "a",
            "client",
            "ok",
            json!({ "server.address": "API.stripe.com" }),
        ),
        span(
            "b",
            "client",
            "error",
            json!({ "net.peer.name": "api.stripe.com" }),
        ),
        span(
            "c",
            "server",
            "ok",
            json!({ "server.address": "us.example" }),
        ),
        // Addresses and local names say nothing about who we depend on.
        span("d", "client", "ok", json!({ "server.address": "10.0.0.7" })),
        span(
            "e",
            "client",
            "ok",
            json!({ "server.address": "localhost" }),
        ),
    ] {
        db.store.insert_raw(&r).await.unwrap();
    }
    let (snapshots, calls) = db
        .store
        .architecture("acme", at(0), at(0), at(60))
        .await
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].nodes[0].name, "new.example");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].host.as_str(), calls[0].calls, calls[0].errors),
        ("api.stripe.com", 2, 1)
    );
    db.cleanup().await;
}
