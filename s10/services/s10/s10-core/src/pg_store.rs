//! PostgreSQL implementation of `RawStore`. This is the store production uses.
//! Queries are checked at runtime, so building doesn't need a DATABASE_URL.

use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, QueryBuilder, Row};
use std::collections::HashMap;

use crate::architecture::{OutboundCalls, Snapshot, SNAPSHOT_NAME};
use crate::file_evidence::{version_of, ErrorGroup, EvidenceRows, IssueFacts, Release};
use crate::raw_row::{RawEnvelopeRejectionRow, RawEnvelopeRow, ScrubEventRow};
use crate::scrub::scrub;
use crate::store::{
    AlertStateRow, BreakdownMeasure, BugRow, DimensionsResult, EnvelopeQuery, EnvelopeRow, GroupBy,
    GroupCount, IssueRow, LlmCostDim, LlmCostRow, MetricsGroup, MetricsQuery, MetricsRow,
    MetricsValue, RawStore, RejectionRow, RetentionCohort, RetentionQuery, ScrubEventSummaryRow,
    SortOrder, StickinessQuery, StickinessResult, TenantSummary, TimeBucket, MAX_QUERY_LIMIT,
    TENANT_COUNT_WINDOW_MS,
};

const TRAFFIC: &str = include_str!("traffic.sql");

// Apply the evidence rules to one bounded tenant window before filtering
// paths or events, so a drill-down cannot change the session classification.
fn traffic_query(
    tenant: Option<&str>,
    from: Option<i64>,
    to: Option<i64>,
    events: Option<Vec<String>>,
) -> QueryBuilder<'static, Postgres> {
    let mut qb = QueryBuilder::new("WITH bounds AS (SELECT ");
    qb.push_bind(tenant.map(str::to_owned))
        .push("::text AS account, ")
        .push_bind(from.map(ms_to_dt))
        .push("::timestamptz AS start_at, ")
        .push_bind(to.map(ms_to_dt))
        .push("::timestamptz AS end_at, ")
        .push_bind(events)
        .push("::text[] AS events), ");
    qb.push("times AS NOT MATERIALIZED (SELECT account, coalesce(start_at,'-infinity') AS lo, coalesce(end_at,'infinity') AS hi, events FROM bounds)");
    qb.push(TRAFFIC);
    qb
}

fn report_query(q: &EnvelopeQuery) -> (QueryBuilder<'static, Postgres>, &'static str) {
    if q.report_only {
        let events =
            (q.kind.as_deref() == Some("page")).then(|| vec!["navigation.viewed".to_owned()]);
        (
            traffic_query(q.tenant_id.as_deref(), q.from_ms, q.to_ms, events),
            "audience",
        )
    } else {
        (QueryBuilder::new(""), "raw_envelopes")
    }
}

// The same normalized path powers suggestions and matching. Never expose
// a URL query or fragment through the page_path dimension.
const PAGE_PATH: &str = r#"coalesce(nullif(regexp_replace(
 regexp_replace(coalesce(nullif(envelope#>>'{context,pathname}',''),
 nullif(envelope#>>'{context,current_url}',''),nullif(envelope#>>'{attributes,pathname}',''),
 CASE WHEN envelope->>'name' LIKE '/%' THEN envelope->>'name' END),
 '[?#].*$',''), '(?i)^https?://[^/]+',''), ''), CASE WHEN envelope#>>'{context,current_url}' ~* '^https?://' THEN '/' END)"#;

/// Longest an `aggregate_envelopes` count may run.
const AGGREGATE_STATEMENT_TIMEOUT_SQL: &str = "SET LOCAL statement_timeout = '25s'";

/// Exists only once `event_identities` holds a complete copy.
const EVENT_IDENTITIES_READY_INDEX: &str = "idx_event_identities_tenant_ingested";

/// Hard cap on distinct event names returned by `dimensions`.
const DIMENSIONS_NAME_CAP: i64 = 200;

const AI_GENERATION: &str = "kind = 'span' AND envelope->>'name' = 'ai.generation'";
const AI_SERVICE: &str = "envelope->'resource'->>'service_name'";
const AI_RELEASE: &str = "envelope->'resource'->>'service_version'";
const AI_OPERATION: &str = "envelope->'attributes'->>'ai.operation'";
const AI_OUTCOME: &str = "envelope->'attributes'->>'ai.outcome'";
const AI_REASON: &str = "envelope->'attributes'->>'ai.failure.reason'";

fn ai_issue_fingerprint_sql() -> String {
    format!("'ai-' || md5(jsonb_build_array({AI_SERVICE}, {AI_OPERATION}, {AI_REASON})::text)")
}

#[derive(Debug, sqlx::FromRow)]
pub struct AiReleaseCohort {
    pub service: String,
    pub release: String,
    pub operation: String,
    pub attempts: i64,
    pub failures: i64,
}

#[derive(Clone)]
pub struct PostgresRawStore {
    pool: PgPool,
}

impl PostgresRawStore {
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        let pool = PgPool::connect(database_url)
            .await
            .context("connect to Postgres")?;
        Ok(Self { pool })
    }

    /// Classified terminal generations per release and operation. Traffic
    /// from retries or legacy attempts without an outcome cannot dilute the rate.
    pub async fn ai_release_cohorts(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
        min_attempts: i64,
    ) -> anyhow::Result<Vec<AiReleaseCohort>> {
        let query = format!(
            "SELECT {AI_SERVICE} AS service, {AI_RELEASE} AS release, \
                    {AI_OPERATION} AS operation, count(*) AS attempts, \
                    count(*) FILTER (WHERE {AI_OUTCOME} = 'failure') AS failures \
             FROM raw_envelopes \
             WHERE tenant_id = $1 AND ingested_at >= $2 AND ingested_at < $3 \
               AND {AI_GENERATION} AND {AI_OUTCOME} IN ('success', 'failure') \
               AND length({AI_SERVICE}) BETWEEN 1 AND 128 \
               AND length({AI_RELEASE}) BETWEEN 1 AND 128 \
               AND length({AI_OPERATION}) BETWEEN 1 AND 128 \
             GROUP BY 1, 2, 3 HAVING count(*) >= $4"
        );
        sqlx::query_as(&query)
            .bind(tenant)
            .bind(ms_to_dt(from_ms))
            .bind(ms_to_dt(to_ms))
            .bind(min_attempts)
            .fetch_all(&self.pool)
            .await
            .context("AI release cohorts query")
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Create `event_identities`, start recording new events into it, and copy
    /// in the events ingested in `[from_ms, to_ms)`. Retention switches to the
    /// table once this finishes. Safe to run again after an interruption.
    pub async fn build_event_identities(&self, from_ms: i64, to_ms: i64) -> anyhow::Result<()> {
        // The trigger goes in first, so no event falls between it and the copy.
        sqlx::raw_sql(include_str!("event_identities.sql"))
            .execute(&self.pool)
            .await
            .context("create event_identities")?;
        // One day at a time keeps each statement short on a small server.
        let mut start = from_ms;
        while start < to_ms {
            let end = start.saturating_add(86_400_000).min(to_ms);
            let copied = sqlx::query(
                "INSERT INTO event_identities (tenant_id, signal_id, ingested_at, name, uid)
                 SELECT tenant_id, signal_id, ingested_at, name, uid FROM (
                   SELECT tenant_id, signal_id, ingested_at, envelope->>'name' AS name,
                          event_identity_uid(envelope) AS uid
                   FROM raw_envelopes
                   WHERE kind = 'event' AND ingested_at >= $1 AND ingested_at < $2
                 ) e WHERE uid IS NOT NULL
                 ON CONFLICT DO NOTHING",
            )
            .bind(ms_to_dt(start))
            .bind(ms_to_dt(end))
            .execute(&self.pool)
            .await
            .context("copy event identities")?
            .rows_affected();
            tracing::info!(from_ms = start, copied, "event identities copied");
            start = end;
        }
        // Built last: this index existing is what marks the copy as complete.
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS {EVENT_IDENTITIES_READY_INDEX}
             ON event_identities (tenant_id, ingested_at)"
        ))
        .execute(&self.pool)
        .await
        .context("index event_identities")?;
        sqlx::query("ANALYZE event_identities")
            .execute(&self.pool)
            .await
            .context("analyze event_identities")?;
        Ok(())
    }
}

/// The release an error names, `''` when it names none.
const BUG_RELEASE: &str = "coalesce(nullif(envelope->'bug'->>'release', ''), \
     nullif(envelope->'resource'->>'service_version', ''), \
     envelope->'attributes'->>'sentry.release', '')";
/// The service an error came from. A Sentry SDK sends no service, so we take a
/// `service` tag, then the name in front of the version in `name@1.2.3`.
const BUG_SERVICE: &str = "coalesce(nullif(envelope->'resource'->>'service_name', ''), \
     nullif(envelope->'attributes'->>'sentry.tag.service', ''), \
     substring(envelope->'attributes'->>'sentry.release' from '^(.+)@[^@]+$'))";
/// Same expression as `idx_re_bug_group_tenant_ingested`, so the index serves it.
const BUG_FINGERPRINT: &str = "coalesce(envelope->'bug'->>'fingerprint', \
     envelope->'attributes'->>'fingerprint', envelope->>'name')";
/// The most different stacks one file-evidence answer reads.
const MAX_ERROR_GROUPS: i64 = 5000;
/// The most text one stack may bring back.
const MAX_STACK_CHARS: i32 = 16_384;

impl PostgresRawStore {
    async fn issue_rows(
        &self,
        tenants: &[String],
        from_ms: i64,
        to_ms: i64,
        limit: i64,
        production: bool,
    ) -> anyhow::Result<Vec<(String, IssueRow, String)>> {
        let (environment, verdict) = if production {
            (
                "lower(btrim(coalesce(nullif(btrim(envelope->'resource'->>'environment'), ''), \
                     envelope->'attributes'->>'sentry.environment'))) IN ('prod', 'production')",
                "(coalesce(s.status, 'open') = 'open' OR (s.status = 'resolved' AND max(r.ingested_at) > s.updated_at))",
            )
        } else {
            ("TRUE", "TRUE")
        };
        let ai_fingerprint = ai_issue_fingerprint_sql();
        let sql = format!(
            "WITH occurrences AS ( \
                SELECT r.*, \
                       coalesce(envelope->'bug'->>'fingerprint', \
                                envelope->'attributes'->>'fingerprint', envelope->>'name', '') AS fp, \
                       coalesce(envelope->>'name', '') AS title, \
                       coalesce(envelope->>'severity', '') AS severity \
                FROM raw_envelopes r \
                WHERE tenant_id = ANY($1) AND kind = 'bug' AND ingested_at >= $2 AND ingested_at < $3 AND {environment} \
                UNION ALL \
                SELECT r.*, {ai_fingerprint} AS fp, \
                       concat({AI_SERVICE}, ' / ', {AI_OPERATION}, ': ', {AI_REASON}) AS title, \
                       'error' AS severity \
                FROM raw_envelopes r \
                WHERE tenant_id = ANY($1) AND ingested_at >= $2 AND ingested_at < $3 AND {environment} \
                  AND {AI_GENERATION} AND {AI_OUTCOME} = 'failure' \
                  AND length({AI_SERVICE}) BETWEEN 1 AND 128 \
                  AND length({AI_OPERATION}) BETWEEN 1 AND 128 \
                  AND length({AI_REASON}) BETWEEN 1 AND 128 \
             ) \
             SELECT r.tenant_id, r.fp, count(*) AS n, \
                (EXTRACT(EPOCH FROM min(r.ingested_at)) * 1000)::bigint AS first_ms, \
                (EXTRACT(EPOCH FROM max(r.ingested_at)) * 1000)::bigint AS last_ms, \
                count(distinct nullif(envelope->'identity'->>'distinct_id', '')) AS affected, \
                (array_agg(CASE WHEN r.kind = 'bug' THEN 'bug' ELSE 'generation' END ORDER BY r.ingested_at DESC, r.signal_id DESC))[1] AS occurrence_kind, \
                (array_agg(r.signal_id ORDER BY r.ingested_at DESC, r.signal_id DESC))[1] AS latest_signal_id, \
                (array_agg(r.title ORDER BY r.ingested_at DESC, r.signal_id DESC))[1] AS title, \
                (array_agg(r.severity ORDER BY r.ingested_at DESC, r.signal_id DESC))[1] AS severity, \
                coalesce(s.status, 'open') AS status, \
                coalesce((EXTRACT(EPOCH FROM s.updated_at) * 1000)::bigint, 0) AS status_updated_ms \
             FROM occurrences r \
             LEFT JOIN issue_states s ON s.tenant_id = r.tenant_id AND s.fingerprint = r.fp \
             GROUP BY r.tenant_id, r.fp, s.status, s.updated_at \
             HAVING {verdict} \
             ORDER BY last_ms DESC, r.tenant_id, r.fp \
             LIMIT $4"
        );

        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        let rows: Vec<PgRow> = sqlx::query(&sql)
            .bind(tenants)
            .bind(ms_to_dt(from_ms))
            .bind(ms_to_dt(to_ms))
            .bind(limit.clamp(1, MAX_QUERY_LIMIT))
            .fetch_all(&mut *tx)
            .await
            .context("issues query")?;
        tx.commit().await?;

        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get("tenant_id")?,
                    IssueRow {
                        fingerprint: r.try_get("fp").context("fp")?,
                        title: r.try_get("title").context("title")?,
                        count: r.try_get("n").context("n")?,
                        first_seen_ms: r.try_get("first_ms").context("first_ms")?,
                        last_seen_ms: r.try_get("last_ms").context("last_ms")?,
                        affected_users: r.try_get("affected").context("affected")?,
                        latest_signal_id: r
                            .try_get("latest_signal_id")
                            .context("latest_signal_id")?,
                        severity: r.try_get("severity").context("severity")?,
                        status: r.try_get("status").context("status")?,
                        status_updated_ms: r
                            .try_get("status_updated_ms")
                            .context("status_updated_ms")?,
                    },
                    r.try_get("occurrence_kind")?,
                ))
            })
            .collect()
    }
}

#[async_trait]
impl RawStore for PostgresRawStore {
    async fn ping(&self) -> anyhow::Result<()> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .context("Postgres ping")?;
        Ok(())
    }

    async fn insert_raw(&self, row: &RawEnvelopeRow) -> anyhow::Result<()> {
        let ingested_at = ms_to_dt(row.ingested_at_ms);
        let mut envelope: serde_json::Value = serde_json::from_str(&row.envelope)
            .unwrap_or(serde_json::Value::String(row.envelope.clone()));
        strip_nul_json(&mut envelope);
        // Untargeted ON CONFLICT DO NOTHING covers both the (tenant_id, signal_id)
        // primary key and the partial (tenant_id, source, source_event_id) dedup index.
        sqlx::query(
            "INSERT INTO raw_envelopes
                (tenant_id, ingested_at, signal_id, kind, envelope, source, source_event_id, received_via)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT DO NOTHING",
        )
        .bind(&row.tenant_id)
        .bind(ingested_at)
        .bind(&row.signal_id)
        .bind(&row.kind)
        .bind(envelope)
        .bind(&row.source)
        .bind(&row.source_event_id)
        .bind(&row.received_via)
        .execute(&self.pool)
        .await
        .context("insert raw_envelopes")?;
        Ok(())
    }

    async fn insert_rejection(&self, row: &RawEnvelopeRejectionRow) -> anyhow::Result<()> {
        let rejected_at = ms_to_dt(row.rejected_at_ms);
        sqlx::query(
            "INSERT INTO raw_envelopes_rejections
                (tenant_id, kind, name, reason, signal_id, distinct_combos, attribute_keys, rejected_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&row.tenant_id)
        .bind(&row.kind)
        .bind(strip_nul(&row.name))
        .bind(strip_nul(&row.reason))
        .bind(&row.signal_id)
        .bind(row.distinct_combos as i64)
        .bind(strip_nul(&row.attribute_keys_sorted))
        .bind(rejected_at)
        .execute(&self.pool)
        .await
        .context("insert raw_envelopes_rejections")?;
        Ok(())
    }

    async fn insert_scrub_events(&self, rows: &[ScrubEventRow]) -> anyhow::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            let occurred_at = ms_to_dt(row.occurred_at_ms);
            sqlx::query(
                "INSERT INTO raw_envelopes_scrub_events
                    (tenant_id, occurred_at, signal_id, kind, rule_label, hits)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&row.tenant_id)
            .bind(occurred_at)
            .bind(&row.signal_id)
            .bind(&row.kind)
            .bind(&row.rule_label)
            .bind(row.hits as i32)
            .execute(&self.pool)
            .await
            .context("insert raw_envelopes_scrub_events")?;
        }
        Ok(())
    }

    async fn timeseries(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
        event_name: Option<&str>,
        bucket: TimeBucket,
    ) -> anyhow::Result<Vec<(i64, i64)>> {
        // `unit` is one of three fixed words, never caller text.
        let unit = time_bucket_unit(bucket);
        let sql = format!(
            "WITH times AS NOT MATERIALIZED (SELECT $1::text AS account,$2::timestamptz AS lo,$3::timestamptz AS hi,ARRAY[]::text[] AS events) {TRAFFIC} SELECT
                EXTRACT(EPOCH FROM date_trunc('{unit}', ingested_at))::bigint * 1000 AS t,
                count(*)::bigint AS c
             FROM journey_signals
             WHERE tenant_id = $1
               AND kind = 'event'
               AND ingested_at >= $2
               AND ingested_at < $3
               AND ($4::text IS NULL OR envelope->>'name' = $4)
             GROUP BY 1
             ORDER BY 1"
        );
        let rows: Vec<PgRow> = sqlx::query(&sql)
            .bind(tenant)
            .bind(ms_to_dt(from_ms))
            .bind(ms_to_dt(to_ms))
            .bind(event_name)
            .fetch_all(&self.pool)
            .await
            .context("timeseries query")?;

        rows.iter()
            .map(|r| {
                let t: i64 = r.try_get("t").context("t column")?;
                let c: i64 = r.try_get("c").context("c column")?;
                Ok((t, c))
            })
            .collect()
    }

    async fn recent_bugs(&self, tenant: &str) -> anyhow::Result<Vec<BugRow>> {
        let rows: Vec<PgRow> = sqlx::query(
            "SELECT
                signal_id,
                EXTRACT(EPOCH FROM ingested_at)::bigint * 1000 AS ingested_at_ms,
                envelope::text AS envelope
             FROM raw_envelopes
             WHERE tenant_id = $1 AND kind = 'bug'
             ORDER BY ingested_at DESC
             LIMIT 50",
        )
        .bind(tenant)
        .fetch_all(&self.pool)
        .await
        .context("recent_bugs query")?;

        rows.iter()
            .map(|r| {
                Ok(BugRow {
                    signal_id: r.try_get("signal_id").context("signal_id")?,
                    ingested_at_ms: r.try_get("ingested_at_ms").context("ingested_at_ms")?,
                    envelope: r.try_get("envelope").context("envelope")?,
                })
            })
            .collect()
    }

    async fn get_envelope(
        &self,
        tenant_id: Option<&str>,
        signal_id: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let row: Option<PgRow> = if let Some(tenant) = tenant_id {
            sqlx::query(
                "SELECT envelope::text AS envelope \
                 FROM raw_envelopes \
                 WHERE signal_id = $1 AND tenant_id = $2 \
                 LIMIT 1",
            )
            .bind(signal_id)
            .bind(tenant)
            .fetch_optional(&self.pool)
            .await
            .context("get_envelope query (with tenant)")?
        } else {
            sqlx::query(
                "SELECT envelope::text AS envelope \
                 FROM raw_envelopes \
                 WHERE signal_id = $1 \
                 LIMIT 1",
            )
            .bind(signal_id)
            .fetch_optional(&self.pool)
            .await
            .context("get_envelope query")?
        };

        match row {
            None => Ok(None),
            Some(r) => {
                let text: String = r.try_get("envelope").context("envelope")?;
                let value: serde_json::Value =
                    serde_json::from_str(&text).context("parse envelope json")?;
                Ok(Some(value))
            }
        }
    }

    async fn query_envelopes(&self, q: &EnvelopeQuery) -> anyhow::Result<Vec<EnvelopeRow>> {
        let (mut qb, source) = report_query(q);
        qb.push(
            "SELECT tenant_id, signal_id, kind, \
             floor(EXTRACT(EPOCH FROM ingested_at)*1000)::bigint AS ingested_at_ms, \
             envelope::text AS envelope \
             FROM ",
        )
        .push(source);
        push_filters(&mut qb, q)?;
        qb.push(match q.order {
            SortOrder::Newest => " ORDER BY ingested_at DESC, tenant_id DESC, signal_id DESC",
            SortOrder::Oldest => " ORDER BY ingested_at ASC, tenant_id ASC, signal_id ASC",
        });
        qb.push(" LIMIT ")
            .push_bind(q.limit.clamp(1, MAX_QUERY_LIMIT));
        qb.push(" OFFSET ").push_bind(q.offset.max(0));

        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '25s'")
            .execute(&mut *tx)
            .await?;
        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("query_envelopes")?;
        tx.commit().await?;

        rows.iter()
            .map(|r| {
                Ok(EnvelopeRow {
                    tenant_id: r.try_get("tenant_id").context("tenant_id")?,
                    signal_id: r.try_get("signal_id").context("signal_id")?,
                    kind: r.try_get("kind").context("kind")?,
                    ingested_at_ms: r.try_get("ingested_at_ms").context("ingested_at_ms")?,
                    envelope: r.try_get("envelope").context("envelope")?,
                })
            })
            .collect()
    }

    async fn eval_summary(
        &self,
        window: &crate::store::EvalWindow,
    ) -> anyhow::Result<crate::store::EvalSummary> {
        // Aggregate in Postgres. No prompt, result text or individual case leaves the store.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        let (passed, failed, unscored, errors) = sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "WITH outcomes AS (
              SELECT CASE
                WHEN envelope#>>'{attributes,outcome}' = 'error' THEN 'error'
                WHEN envelope#>>'{attributes,pass}' = 'true' THEN 'pass'
                WHEN envelope#>>'{attributes,pass}' = 'false' THEN 'fail'
                ELSE envelope#>>'{attributes,outcome}' END AS verdict
              FROM raw_envelopes
              WHERE kind = 'eval' AND ingested_at >= $1 AND ingested_at < $2
                AND ($3::text IS NULL OR tenant_id = $3)
                AND ($4::text IS NULL OR envelope->>'name' = $4)
                AND ($5::text IS NULL OR envelope#>>'{attributes,ai.operation}' = $5)
                AND ($6::text IS NULL OR envelope#>>'{resource,service_version}' = $6)
            )
            SELECT count(*) FILTER (WHERE verdict = 'pass'),
                   count(*) FILTER (WHERE verdict = 'fail'),
                   count(*) FILTER (WHERE coalesce(verdict,'') NOT IN ('pass','fail','error')),
                   count(*) FILTER (WHERE verdict = 'error') FROM outcomes",
        )
        .bind(ms_to_dt(window.from_ms))
        .bind(ms_to_dt(window.to_ms))
        .bind(&window.tenant)
        .bind(&window.suite)
        .bind(&window.operation)
        .bind(&window.release)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(crate::store::EvalSummary {
            passed,
            failed,
            unscored,
            errors,
        })
    }

    async fn operation_signals(
        &self,
        q: &EnvelopeQuery,
    ) -> anyhow::Result<Vec<crate::llm_operations::OperationSignal>> {
        let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
            "SELECT tenant_id, signal_id, jsonb_build_object(
                'name', envelope->'name',
                'attributes', envelope->'attributes',
                'measurements', envelope->'measurements',
                'resource', envelope->'resource',
                'trace_context', envelope->'trace_context',
                'body', jsonb_build_object(
                    'ai.operation', envelope#>'{body,ai.operation}',
                    'ai.outcome', envelope#>'{body,ai.outcome}',
                    'ai.provider', envelope#>'{body,ai.provider}',
                    'ai.model', envelope#>'{body,ai.model}',
                    'input_tokens', envelope#>'{body,input_tokens}',
                    'output_tokens', envelope#>'{body,output_tokens}',
                    'cost_usd', envelope#>'{body,cost_usd}'
                ),
                'span', jsonb_build_object(
                    'start_time', envelope#>'{span,start_time}',
                    'end_time', envelope#>'{span,end_time}'
                )
            ) AS attempt FROM raw_envelopes",
        );
        push_filters(&mut qb, q)?;
        qb.push(
            " AND envelope->>'name' IN ('ai.operation', 'ai.generation')
                  AND nullif(envelope#>>'{attributes,ai.operation_id}', '') IS NOT NULL",
        );

        let mut tx = self.pool.begin().await.context("operation_signals begin")?;
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await
            .context("operation_signals set statement_timeout")?;
        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("operation_signals query")?;
        tx.commit().await.context("operation_signals commit")?;

        let mut attempts = Vec::with_capacity(rows.len());
        for row in rows {
            let env: serde_json::Value = row.try_get("attempt")?;
            if let Some(attempt) = crate::llm_operations::OperationSignal::from_envelope(
                row.try_get("tenant_id")?,
                row.try_get("signal_id")?,
                &env,
            ) {
                attempts.push(attempt);
            }
        }
        Ok(attempts)
    }

    async fn aggregate_envelopes(
        &self,
        q: &EnvelopeQuery,
        group_by: GroupBy,
    ) -> anyhow::Result<Vec<GroupCount>> {
        let group_expr = match group_by {
            GroupBy::Tenant => "tenant_id",
            GroupBy::Kind => "kind",
            GroupBy::Name => "coalesce(envelope->>'name', '')",
            GroupBy::Hour => {
                "to_char(date_trunc('hour', ingested_at), 'YYYY-MM-DD\"T\"HH24:00:00Z')"
            }
            GroupBy::Day => "to_char(date_trunc('day', ingested_at), 'YYYY-MM-DD')",
            GroupBy::Category => "coalesce(envelope->>'category', '')",
        };
        let (mut qb, source) = report_query(q);
        qb.push("SELECT ")
            .push(group_expr)
            .push(" AS k, count(*)::bigint AS c FROM ")
            .push(source);
        push_filters(&mut qb, q)?;
        qb.push(" GROUP BY 1 ORDER BY c DESC, k ASC LIMIT ")
            .push_bind(q.limit.clamp(1, MAX_QUERY_LIMIT));

        // Bound the scan so a wide window fails with a timeout the handler can
        // name, before the server default or the caller's own deadline does.
        let mut tx = self
            .pool
            .begin()
            .await
            .context("aggregate_envelopes begin")?;
        sqlx::query(AGGREGATE_STATEMENT_TIMEOUT_SQL)
            .execute(&mut *tx)
            .await
            .context("aggregate_envelopes set statement_timeout")?;
        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("aggregate_envelopes")?;
        tx.commit().await.context("aggregate_envelopes commit")?;

        rows.iter()
            .map(|r| {
                Ok(GroupCount {
                    key: r.try_get("k").context("k")?,
                    count: r.try_get("c").context("c")?,
                })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    async fn breakdown(
        &self,
        tenant: &str,
        kind: &str,
        dim: &str,
        measure: BreakdownMeasure,
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<GroupCount>> {
        let mut qb = traffic_query(
            Some(tenant),
            Some(from_ms),
            Some(to_ms),
            match kind {
                "page" => Some(vec!["navigation.viewed".to_owned()]),
                "event" => Some(Vec::new()),
                _ => None,
            },
        );
        qb.push("SELECT ");
        // The dim expression is either a fixed allowlisted fragment or a bound
        // key under a fixed `attributes`/`context` root. Caller text is never
        // pasted into SQL.
        match breakdown_nested_key(dim) {
            Some(rk) => {
                let (root, key) = rk?;
                qb.push("coalesce(envelope->'")
                    .push(root)
                    .push("'->>")
                    .push_bind(key.to_string())
                    .push(", '')");
            }
            None => {
                qb.push(breakdown_dim_to_sql(dim)?);
            }
        }
        // The measure expression is a fixed fragment picked by the enum, so no
        // caller text reaches SQL. `uniques` counts distinct visitors exactly:
        // `distinct_id` when present, else `anonymous_id` (that's how the
        // browser SDK tags anonymous sessions). Empty or missing ids are
        // ignored.
        let measure_sql = match measure {
            BreakdownMeasure::Events => "count(*)::bigint",
            BreakdownMeasure::Uniques => {
                "count(distinct coalesce('u:' || nullif(envelope->'identity'->>'distinct_id', ''), \
                 'a:' || nullif(envelope->'identity'->>'anonymous_id', '')))::bigint"
            }
        };
        qb.push(" AS k, ")
            .push(measure_sql)
            .push(" AS c FROM journey_signals WHERE tenant_id = ")
            .push_bind(tenant.to_string())
            .push(" AND kind = ")
            .push_bind(kind.to_string());
        if dim == "page_path" {
            qb.push(" AND kind = 'page' AND (")
                .push(PAGE_PATH)
                .push(") LIKE '/%'");
        }
        // Grouping by `kind` measures delivery (signal coverage), so it counts
        // every event. Any other dimension is a report and omits automatic ones.
        if kind == "event" && dim != "kind" {
            qb.push(" AND lower(coalesce(envelope->>'name','')) <> ALL(")
                .push_bind(crate::store::AUTOMATIC_EVENTS)
                .push(")");
        }
        qb.push(" AND ingested_at >= ")
            .push_bind(ms_to_dt(from_ms))
            .push(" AND ingested_at < ")
            .push_bind(ms_to_dt(to_ms))
            .push(" GROUP BY 1 ORDER BY c DESC, k ASC LIMIT ")
            .push_bind(limit.clamp(1, MAX_QUERY_LIMIT));

        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '25s'")
            .execute(&mut *tx)
            .await?;
        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("breakdown query")?;
        tx.commit().await?;

        rows.iter()
            .map(|r| {
                Ok(GroupCount {
                    key: r.try_get("k").context("k")?,
                    count: r.try_get("c").context("c")?,
                })
            })
            .collect()
    }

    async fn llm_cost(
        &self,
        tenant: Option<&str>,
        dim: LlmCostDim,
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<LlmCostRow>> {
        // The group expression is one of a few fixed fragments picked by the
        // enum, so no caller text reaches SQL. Numbers are only cast when they
        // look numeric, so one bad value counts as 0 instead of failing the
        // whole query. Numbers and the model/provider dims fall back to `body`
        // fields, because early emitters (rust-blog) put tokens and ai.* keys
        // there. The fallback keeps that old data usable.
        //
        // SQL groups by (dim key, provider, model). That way rows with no
        // recorded `cost_usd` can be priced per model in Rust
        // (`pricing::estimate_cost_usd`) without double counting. The fold
        // below then merges rows back down to the dim key.
        let group_expr = llm_cost_dim_to_sql(dim);
        let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("SELECT ");
        qb.push(group_expr)
            .push(
                " AS k, \
                 coalesce(envelope->'attributes'->>'ai.provider', envelope->'body'->>'ai.provider', '') AS provider, \
                 coalesce(envelope->'attributes'->>'ai.model', envelope->'body'->>'ai.model', '') AS model, \
                 count(*)::bigint AS calls, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'input_tokens', envelope->'body'->>'input_tokens'))), 0)::bigint AS input_tokens, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'output_tokens', envelope->'body'->>'output_tokens'))), 0)::bigint AS output_tokens, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'total_tokens', envelope->'body'->>'total_tokens'))), 0)::bigint AS total_tokens, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'cost_usd', envelope->'body'->>'cost_usd'))), 0)::float8 AS cost_usd, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'input_tokens', envelope->'body'->>'input_tokens'))) \
                   FILTER (WHERE coalesce(envelope->'measurements'->>'cost_usd', envelope->'body'->>'cost_usd') IS NULL), 0)::bigint AS unpriced_input_tokens, \
                 coalesce(sum(pg_temp.safe_num(coalesce(envelope->'measurements'->>'output_tokens', envelope->'body'->>'output_tokens'))) \
                   FILTER (WHERE coalesce(envelope->'measurements'->>'cost_usd', envelope->'body'->>'cost_usd') IS NULL), 0)::bigint AS unpriced_output_tokens \
                 FROM raw_envelopes \
                 WHERE ((kind = 'event' AND envelope->>'name' = 'ai.usage') \
                        OR (kind = 'span' AND envelope->>'name' = 'ai.generation')) \
                 AND ingested_at >= ",
            )
            .push_bind(ms_to_dt(from_ms))
            .push(" AND ingested_at < ")
            .push_bind(ms_to_dt(to_ms));
        if let Some(t) = tenant {
            qb.push(" AND tenant_id = ").push_bind(t.to_string());
        }
        // The SQL limit caps (dim, provider, model) subgroups, not final rows.
        // The Rust fold below applies the caller's `limit` after merging.
        // There are only a handful of model/provider pairs, so MAX_QUERY_LIMIT
        // shouldn't ever kick in. It's just a safety net.
        qb.push(" GROUP BY 1, 2, 3 LIMIT ")
            .push_bind(MAX_QUERY_LIMIT);

        // statement_timeout + the inline safe_num() helper live in a single
        // transaction so the helper is in scope for the rollup query.
        let mut tx = self.pool.begin().await.context("llm_cost begin")?;
        sqlx::query("SET LOCAL statement_timeout = '30s'")
            .execute(&mut *tx)
            .await
            .context("llm_cost set statement_timeout")?;
        // A SQL-language helper that casts only numeric-looking text (incl.
        // optional exponent), returning 0 for NULL/malformed input.
        sqlx::query(
            "CREATE OR REPLACE FUNCTION pg_temp.safe_num(t text) RETURNS numeric \
             LANGUAGE sql IMMUTABLE AS $$ \
               SELECT CASE WHEN t ~ '^-?[0-9]+(\\.[0-9]+)?([eE][-+]?[0-9]+)?$' \
                           THEN t::numeric ELSE 0 END $$",
        )
        .execute(&mut *tx)
        .await
        .context("llm_cost define safe_num")?;

        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("llm_cost query")?;
        tx.commit().await.context("llm_cost commit")?;

        // Fold (dim, provider, model) subgroups back to the dim key, pricing
        // unrecorded-cost tokens per model. Recorded costs always win; the
        // estimate covers only rows whose cost_usd was absent.
        let mut folded: HashMap<String, LlmCostRow> = HashMap::new();
        for r in rows.iter() {
            let key: String = r.try_get("k").context("k")?;
            let provider: String = r.try_get("provider").context("provider")?;
            let model: String = r.try_get("model").context("model")?;
            let calls: i64 = r.try_get("calls").context("calls")?;
            let input_tokens: i64 = r.try_get("input_tokens").context("input_tokens")?;
            let output_tokens: i64 = r.try_get("output_tokens").context("output_tokens")?;
            let total_tokens: i64 = r.try_get("total_tokens").context("total_tokens")?;
            let recorded_cost: f64 = r.try_get("cost_usd").context("cost_usd")?;
            let unpriced_in: i64 = r
                .try_get("unpriced_input_tokens")
                .context("unpriced_input_tokens")?;
            let unpriced_out: i64 = r
                .try_get("unpriced_output_tokens")
                .context("unpriced_output_tokens")?;

            let cost_usd = recorded_cost
                + crate::pricing::estimate_cost_usd(&provider, &model, unpriced_in, unpriced_out)
                    .unwrap_or(0.0);
            // Emitters that send only input/output (no total_tokens) would sum
            // total as 0 — backfill from the parts so totals stay meaningful.
            let total_tokens = total_tokens.max(input_tokens + output_tokens);

            let e = folded.entry(key.clone()).or_insert(LlmCostRow {
                key,
                calls: 0,
                input_tokens: 0,
                output_tokens: 0,
                total_tokens: 0,
                cost_usd: 0.0,
            });
            e.calls += calls;
            e.input_tokens += input_tokens;
            e.output_tokens += output_tokens;
            e.total_tokens += total_tokens;
            e.cost_usd += cost_usd;
        }

        let mut out: Vec<LlmCostRow> = folded.into_values().collect();
        match dim {
            // Chronological for spend-over-time charts.
            LlmCostDim::Day => out.sort_by(|a, b| a.key.cmp(&b.key)),
            // Categorical dims: spend descending, key as tiebreak.
            _ => out.sort_by(|a, b| {
                b.cost_usd
                    .partial_cmp(&a.cost_usd)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.key.cmp(&b.key))
            }),
        }
        out.truncate(limit.clamp(1, MAX_QUERY_LIMIT) as usize);
        Ok(out)
    }

    async fn funnel(
        &self,
        tenant: &str,
        steps: &[String],
        window_hours: i64,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<Vec<i64>> {
        if steps.len() < 2 {
            anyhow::bail!("funnel requires at least 2 steps");
        }

        // Native pages and named events are separate namespaces. Keep the
        // event-only plan cheap, including for legacy event names like page_view.
        let pages = steps.iter().any(|s| s.starts_with("page:/"));
        let mut qb = traffic_query(
            Some(tenant),
            Some(from_ms),
            Some(to_ms),
            Some(steps.to_vec()),
        );
        qb.push(
            ", base AS (SELECT coalesce('u:' || nullif(envelope#>>'{identity,distinct_id}',''),              'a:' || nullif(envelope#>>'{identity,anonymous_id}','')) AS uid, ",
        );
        let key = if pages {
            format!("CASE WHEN kind='page' THEN 'page:' || ({PAGE_PATH}) WHEN envelope->>'name' NOT LIKE 'page:/%' THEN envelope->>'name' END")
        } else {
            "envelope->>'name'".to_string()
        };
        qb.push(&key)
            .push(" AS name, ingested_at AS ts FROM journey_signals WHERE tenant_id = ")
            .push_bind(tenant.to_string())
            .push(if pages { " AND kind IN ('event','page')" } else { " AND kind='event'" })
            .push(" AND ingested_at >= ")
            .push_bind(ms_to_dt(from_ms))
            .push(" AND ingested_at < ")
            .push_bind(ms_to_dt(to_ms))
            .push(" AND coalesce(nullif(envelope#>>'{identity,distinct_id}',''),envelope#>>'{identity,anonymous_id}','') <> '' AND (")
            .push(&key)
            .push(") = ANY(")
            .push_bind(steps.to_vec())
            .push("))");

        // Step 0: first occurrence of step[0] per identity.
        qb.push(", s0 AS (SELECT uid, min(ts) AS t0 FROM base WHERE name = ")
            .push_bind(steps[0].clone())
            .push(" GROUP BY uid)");

        // Step N: first occurrence of step[N] after step[N-1] and within the
        // window measured from step 0. Carries t0 forward for the window bound.
        for (i, step) in steps.iter().enumerate().skip(1) {
            let prev = i - 1;
            // Different steps may share a timestamp (one batch), so `>=`. But
            // a repeated step (`page_view,page_view`) must be a *later* event,
            // or the same event satisfies both and conversion reads 100%.
            let after = if *step == steps[prev] { ">" } else { ">=" };
            qb.push(format!(
                ", s{i} AS (SELECT b.uid, s{prev}.t0, min(b.ts) AS t{i} \
                 FROM base b JOIN s{prev} ON b.uid = s{prev}.uid \
                 WHERE b.name = "
            ))
            .push_bind(step.clone())
            .push(format!(
                " AND b.ts {after} s{prev}.t{prev} AND b.ts <= s{prev}.t0 + ("
            ))
            .push_bind(window_hours)
            .push(format!(" * interval '1 hour') GROUP BY b.uid, s{prev}.t0)"));
        }

        // One row of per-step distinct-identity counts.
        qb.push(" SELECT ");
        for i in 0..steps.len() {
            if i > 0 {
                qb.push(", ");
            }
            qb.push(format!("(SELECT count(*)::bigint FROM s{i}) AS c{i}"));
        }

        let mut tx = self.pool.begin().await.context("funnel tx begin")?;
        sqlx::query("SET LOCAL statement_timeout = '30s'")
            .execute(&mut *tx)
            .await
            .context("funnel set statement_timeout")?;
        let row = qb
            .build()
            .fetch_one(&mut *tx)
            .await
            .context("funnel query")?;
        tx.commit().await.context("funnel tx commit")?;

        (0..steps.len())
            .map(|i| {
                row.try_get::<i64, _>(format!("c{i}").as_str())
                    .with_context(|| format!("c{i}"))
            })
            .collect()
    }

    async fn site_report(
        &self,
        tenant: &str,
        from: i64,
        to: i64,
        goal: &str,
        step: i64,
    ) -> anyhow::Result<serde_json::Value> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(AGGREGATE_STATEMENT_TIMEOUT_SQL)
            .execute(&mut *tx)
            .await?;
        let report = sqlx::query_scalar(concat!(
            "WITH times AS NOT MATERIALIZED (SELECT $1::text AS account,$2::timestamptz AS lo,$3::timestamptz AS hi,ARRAY['navigation.viewed','web_vitals',$4]::text[] AS events)",
            include_str!("traffic.sql"),
            include_str!("site.sql")
        ))
        .bind(tenant)
        .bind(ms_to_dt(from))
        .bind(ms_to_dt(to))
        .bind(goal)
        .bind(step as f64)
        .fetch_one(&mut *tx)
        .await
        .context("site report")?;
        tx.commit().await?;
        Ok(report)
    }

    async fn retention(&self, q: &RetentionQuery<'_>) -> anyhow::Result<Vec<RetentionCohort>> {
        // Granularity is resolved to a static date_trunc unit + period length;
        // caller text never reaches SQL.
        let (trunc_unit, period_secs): (&str, i64) = match q.granularity {
            "day" => ("day", 86_400),
            "week" => ("week", 604_800),
            other => anyhow::bail!("unsupported retention granularity: {other}"),
        };
        let periods = q.periods.clamp(1, 52);

        let mut tx = self.pool.begin().await.context("retention tx begin")?;
        sqlx::query("SET LOCAL statement_timeout = '30s'")
            .execute(&mut *tx)
            .await
            .context("retention set statement_timeout")?;
        let narrow: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(EVENT_IDENTITIES_READY_INDEX)
            .fetch_one(&mut *tx)
            .await
            .context("retention source check")?;
        // Until `build_event_identities` has run, read the raw envelopes. That
        // gives the same answer but is slow for a busy tenant.
        let (uid, name_col, source) = if narrow {
            ("uid", "name", "event_identities WHERE tenant_id = ")
        } else {
            (
                "coalesce('u:' || nullif(envelope->'identity'->>'distinct_id',''),
                          'a:' || nullif(envelope->'identity'->>'anonymous_id',''))",
                "envelope->>'name'",
                "raw_envelopes WHERE kind='event' AND tenant_id = ",
            )
        };
        // Period zero is the full cohort, even for a different return event.
        // Read the bounded event window once and join on a namespaced identity.
        let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(format!(
            "WITH events AS MATERIALIZED (
              SELECT {uid} AS uid, {name_col} AS name,
                     date_trunc('{trunc_unit}', ingested_at AT TIME ZONE 'UTC') AS period
              FROM {source}"
        ));
        qb.push_bind(q.tenant.to_owned())
            .push(" AND ingested_at >= ")
            .push_bind(ms_to_dt(q.from_ms))
            .push(" AND ingested_at < ")
            .push_bind(ms_to_dt(q.to_ms));
        if let Some(name) = q.return_event {
            qb.push(format!(" AND {name_col} IN ("))
                .push_bind(q.cohort_event.to_owned())
                .push(",")
                .push_bind(name.to_owned())
                .push(")");
        } else {
            qb.push(format!(" AND ({name_col} = "))
                .push_bind(q.cohort_event.to_owned())
                .push(format!(" OR lower(coalesce({name_col},'')) <> ALL("))
                .push_bind(crate::store::AUTOMATIC_EVENTS)
                .push("))");
        }
        qb.push(
            "), cohort AS (
              SELECT uid, min(period) AS start_at FROM events WHERE uid IS NOT NULL AND name = ",
        )
        .push_bind(q.cohort_event.to_owned())
        .push(
            " GROUP BY uid), activity AS (
              SELECT start_at, uid, 0 AS period_index FROM cohort
              UNION ALL SELECT c.start_at, c.uid,
              floor(extract(epoch FROM (e.period-c.start_at)) / ",
        )
        .push_bind(period_secs)
        .push(")::int FROM cohort c JOIN events e ON e.uid=c.uid AND e.period>c.start_at");
        if let Some(name) = q.return_event {
            qb.push(" AND e.name = ").push_bind(name.to_owned());
        } else {
            qb.push(" AND lower(coalesce(e.name,'')) <> ALL(")
                .push_bind(crate::store::AUTOMATIC_EVENTS)
                .push(")");
        }
        qb.push(
            ") SELECT to_char(start_at,'YYYY-MM-DD') AS cohort, period_index,
                 count(DISTINCT uid)::bigint AS c FROM activity WHERE period_index < ",
        )
        .push_bind(periods)
        .push(" GROUP BY start_at, period_index ORDER BY start_at, period_index");

        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("retention query")?;
        tx.commit().await.context("retention tx commit")?;

        // Pivot (cohort, period_index, count) rows into per-cohort size vectors.
        let mut cohorts: Vec<RetentionCohort> = Vec::new();
        for r in rows.iter() {
            let cohort: String = r.try_get("cohort").context("cohort")?;
            let idx: i32 = r.try_get("period_index").context("period_index")?;
            let count: i64 = r.try_get("c").context("c")?;
            if cohorts.last().map(|c| c.cohort.as_str()) != Some(cohort.as_str()) {
                cohorts.push(RetentionCohort {
                    cohort: cohort.clone(),
                    sizes: vec![0; periods as usize],
                });
            }
            if let Some(last) = cohorts.last_mut() {
                if (idx as usize) < last.sizes.len() {
                    last.sizes[idx as usize] = count;
                }
            }
        }
        Ok(cohorts)
    }

    async fn stickiness(&self, q: &StickinessQuery<'_>) -> anyhow::Result<StickinessResult> {
        // Granularity resolves to a static `date_trunc` literal; caller text
        // never reaches SQL.
        let trunc_unit = granularity_trunc(q.granularity)?;

        let mut tx = self.pool.begin().await.context("stickiness tx begin")?;
        sqlx::query("SET LOCAL statement_timeout = '30s'")
            .execute(&mut *tx)
            .await?;
        let mut qb = QueryBuilder::<Postgres>::new("");
        push_stickiness_activity(&mut qb, trunc_unit, q);
        qb.push(
            ", per_user AS (SELECT count(*) AS periods FROM activity GROUP BY uid)
             SELECT false AS series, periods AS bucket, count(*) AS n FROM per_user GROUP BY periods
             UNION ALL
             SELECT true, EXTRACT(EPOCH FROM period)::bigint * 1000, count(*)
             FROM activity GROUP BY period ORDER BY series, bucket",
        );
        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("stickiness query")?;
        tx.commit().await?;
        let mut histogram = Vec::new();
        let mut period_active = Vec::new();
        for row in rows {
            let point = (row.try_get("bucket")?, row.try_get("n")?);
            if row.try_get::<bool, _>("series")? {
                period_active.push(point);
            } else {
                histogram.push(point);
            }
        }

        Ok(StickinessResult {
            histogram,
            period_active,
        })
    }

    async fn dimensions(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<DimensionsResult> {
        // Distinct event names, ordered by most-recent activity, capped.
        let name_rows = sqlx::query(
            "SELECT envelope->>'name' AS k, max(ingested_at) AS last_seen \
             FROM raw_envelopes \
             WHERE tenant_id = $1 AND kind = 'event' \
               AND ingested_at >= $2 AND ingested_at < $3 \
               AND coalesce(envelope->>'name', '') <> '' \
             GROUP BY 1 ORDER BY last_seen DESC LIMIT $4",
        )
        .bind(tenant)
        .bind(ms_to_dt(from_ms))
        .bind(ms_to_dt(to_ms))
        .bind(DIMENSIONS_NAME_CAP)
        .fetch_all(&self.pool)
        .await
        .context("dimensions names query")?;
        let event_names = name_rows
            .iter()
            .map(|r| r.try_get::<String, _>("k").context("k"))
            .collect::<anyhow::Result<Vec<_>>>()?;

        // Distinct kinds seen for the tenant in the window.
        let kind_rows = sqlx::query(
            "SELECT DISTINCT kind FROM raw_envelopes \
             WHERE tenant_id = $1 AND ingested_at >= $2 AND ingested_at < $3 \
             ORDER BY kind",
        )
        .bind(tenant)
        .bind(ms_to_dt(from_ms))
        .bind(ms_to_dt(to_ms))
        .fetch_all(&self.pool)
        .await
        .context("dimensions kinds query")?;
        let kinds = kind_rows
            .iter()
            .map(|r| r.try_get::<String, _>("kind").context("kind"))
            .collect::<anyhow::Result<Vec<_>>>()?;

        // Distinct non-empty categories seen for the tenant in the window.
        let cat_rows = sqlx::query(
            "SELECT DISTINCT envelope->>'category' AS c FROM raw_envelopes \
             WHERE tenant_id = $1 AND ingested_at >= $2 AND ingested_at < $3 \
               AND coalesce(envelope->>'category', '') <> '' \
             ORDER BY c",
        )
        .bind(tenant)
        .bind(ms_to_dt(from_ms))
        .bind(ms_to_dt(to_ms))
        .fetch_all(&self.pool)
        .await
        .context("dimensions categories query")?;
        let categories = cat_rows
            .iter()
            .map(|r| r.try_get::<String, _>("c").context("c"))
            .collect::<anyhow::Result<Vec<_>>>()?;

        Ok(DimensionsResult {
            event_names,
            kinds,
            categories,
        })
    }

    async fn issues(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<IssueRow>> {
        Ok(self
            .issue_rows(&[tenant.to_owned()], from_ms, to_ms, limit, false)
            .await?
            .into_iter()
            .map(|(_, issue, _)| issue)
            .collect())
    }

    async fn file_evidence(
        &self,
        tenant: &str,
        service: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<EvidenceRows> {
        let (from, to) = (ms_to_dt(from_ms), ms_to_dt(to_ms));
        let ours = format!("tenant_id = $1 AND kind = 'bug' AND {BUG_SERVICE} = $2");
        let window = format!("{ours} AND ingested_at >= $3 AND ingested_at < $4");
        // One snapshot for every read, so the counts agree with each other.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;

        let errors_total: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM raw_envelopes WHERE {window}"
        ))
        .bind(tenant)
        .bind(service)
        .bind(from)
        .bind(to)
        .fetch_one(&mut *tx)
        .await
        .context("count errors")?;

        let rows: Vec<PgRow> = sqlx::query(&format!(
            "SELECT fp, release, frames, stack, count(*) AS n, \
                    (EXTRACT(EPOCH FROM min(ingested_at)) * 1000)::bigint AS first_ms, \
                    (EXTRACT(EPOCH FROM max(ingested_at)) * 1000)::bigint AS last_ms, \
                    (array_agg(title ORDER BY ingested_at DESC, signal_id DESC))[1] AS title \
             FROM (SELECT ingested_at, signal_id, coalesce({BUG_FINGERPRINT}, '') AS fp, \
                          {BUG_RELEASE} AS release, \
                          coalesce(envelope->'bug'->'frames', '[]'::jsonb) AS frames, \
                          left(coalesce(envelope->'bug'->>'stack', ''), {MAX_STACK_CHARS}) AS stack, \
                          coalesce(envelope->>'name', '') AS title \
                   FROM raw_envelopes WHERE {window}) b \
             GROUP BY fp, release, frames, stack \
             ORDER BY n DESC, last_ms DESC, fp LIMIT {MAX_ERROR_GROUPS}"
        ))
        .bind(tenant)
        .bind(service)
        .bind(from)
        .bind(to)
        .fetch_all(&mut *tx)
        .await
        .context("group errors")?;
        let mut groups = Vec::with_capacity(rows.len());
        for r in &rows {
            let frames: serde_json::Value = r.try_get("frames")?;
            groups.push(ErrorGroup {
                fingerprint: r.try_get("fp")?,
                title: scrub(&r.try_get::<String, _>("title")?),
                release: r.try_get("release")?,
                // Frames we cannot read fall back to the text.
                frames: serde_json::from_value(frames).unwrap_or_default(),
                stack: r.try_get("stack")?,
                count: r.try_get("n")?,
                first_ms: r.try_get("first_ms")?,
                last_ms: r.try_get("last_ms")?,
            });
        }

        let mut fingerprints: Vec<String> = groups.iter().map(|g| g.fingerprint.clone()).collect();
        fingerprints.sort_unstable();
        fingerprints.dedup();
        let facts: Vec<PgRow> = sqlx::query(&format!(
            "WITH ever AS (SELECT DISTINCT ON ({BUG_FINGERPRINT}) {BUG_FINGERPRINT} AS fp, \
                                  ingested_at, {BUG_RELEASE} AS release \
                           FROM raw_envelopes \
                           WHERE {ours} AND {BUG_FINGERPRINT} = ANY($5) \
                           ORDER BY {BUG_FINGERPRINT}, ingested_at, signal_id), \
                  met AS (SELECT {BUG_FINGERPRINT} AS fp, \
                                 count(DISTINCT nullif(envelope->'identity'->>'distinct_id', '')) AS users \
                          FROM raw_envelopes WHERE {window} GROUP BY 1) \
             SELECT ever.fp, ever.release, coalesce(met.users, 0) AS users, \
                    (EXTRACT(EPOCH FROM ever.ingested_at) * 1000)::bigint AS first_ms, \
                    coalesce(s.status, 'open') AS status, \
                    coalesce((EXTRACT(EPOCH FROM s.updated_at) * 1000)::bigint, 0) AS updated_ms \
             FROM ever LEFT JOIN met USING (fp) \
             LEFT JOIN issue_states s ON s.tenant_id = $1 AND s.fingerprint = ever.fp"
        ))
        .bind(tenant)
        .bind(service)
        .bind(from)
        .bind(to)
        .bind(&fingerprints)
        .fetch_all(&mut *tx)
        .await
        .context("issue facts")?;
        let mut issues = HashMap::new();
        for r in &facts {
            issues.insert(
                r.try_get("fp")?,
                IssueFacts {
                    users: r.try_get("users")?,
                    status: r.try_get("status")?,
                    status_updated_ms: r.try_get("updated_ms")?,
                    first_ms: r.try_get("first_ms")?,
                    first_release: r.try_get("release")?,
                },
            );
        }

        let mut names: Vec<String> = groups
            .iter()
            .map(|g| g.release.clone())
            .chain(
                issues
                    .values()
                    .map(|i: &IssueFacts| i.first_release.clone()),
            )
            .flat_map(|name| [version_of(service, &name).to_string(), name])
            .collect();
        names.sort_unstable();
        names.dedup();
        let known: Vec<PgRow> = sqlx::query(
            "SELECT service, version, repo, commit_sha, build_root, path_prefix FROM releases \
             WHERE tenant_id = $1 AND service = $2 AND version = ANY($3)",
        )
        .bind(tenant)
        .bind(service)
        .bind(&names)
        .fetch_all(&mut *tx)
        .await
        .context("releases")?;
        tx.commit().await?;
        let mut releases = HashMap::new();
        for r in &known {
            let version: String = r.try_get("version")?;
            releases.insert(
                version.clone(),
                Release {
                    service: r.try_get("service")?,
                    version,
                    repo: r.try_get("repo")?,
                    commit_sha: r.try_get("commit_sha")?,
                    build_root: r.try_get("build_root")?,
                    path_prefix: r.try_get("path_prefix")?,
                },
            );
        }
        Ok(EvidenceRows {
            errors_total,
            groups,
            issues,
            releases,
        })
    }

    async fn upsert_release(&self, tenant: &str, release: &Release) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO releases \
                (tenant_id, service, version, repo, commit_sha, build_root, path_prefix) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (tenant_id, service, version) DO UPDATE SET \
                repo = excluded.repo, commit_sha = excluded.commit_sha, \
                build_root = excluded.build_root, path_prefix = excluded.path_prefix",
        )
        .bind(tenant)
        .bind(&release.service)
        .bind(&release.version)
        .bind(&release.repo)
        .bind(&release.commit_sha)
        .bind(&release.build_root)
        .bind(&release.path_prefix)
        .execute(&self.pool)
        .await
        .context("upsert release")?;
        Ok(())
    }

    async fn architecture(
        &self,
        tenant: &str,
        since_ms: i64,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<(Vec<Snapshot>, Vec<OutboundCalls>)> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        let bodies: Vec<serde_json::Value> = sqlx::query_scalar(
            "SELECT DISTINCT ON (envelope->'body'->>'provider') envelope->'body' \
             FROM raw_envelopes \
             WHERE tenant_id = $1 AND kind = 'raw' AND ingested_at >= $2 \
               AND envelope->>'name' = $3 AND envelope->'body'->>'provider' <> '' \
             ORDER BY envelope->'body'->>'provider', ingested_at DESC LIMIT 100",
        )
        .bind(tenant)
        .bind(ms_to_dt(since_ms))
        .bind(SNAPSHOT_NAME)
        .fetch_all(&mut *tx)
        .await
        .context("architecture snapshots")?;
        // `server.address` is the current OpenTelemetry name, `net.peer.name` the
        // one before it.
        let calls: Vec<PgRow> = sqlx::query(
            "SELECT service, host, count(*) AS calls, count(*) FILTER (WHERE failed) AS errors \
             FROM (SELECT envelope->'resource'->>'service_name' AS service, \
                          lower(coalesce(nullif(envelope->'attributes'->>'server.address', ''), \
                                         envelope->'attributes'->>'net.peer.name')) AS host, \
                          coalesce(envelope->'span'->>'status' = 'error', false) AS failed \
                   FROM raw_envelopes \
                   WHERE tenant_id = $1 AND kind = 'span' AND ingested_at >= $2 AND ingested_at < $3 \
                     AND envelope->'span'->>'kind' = 'client') s \
             WHERE service <> '' AND host LIKE '%.%' AND host ~ '[a-z]' \
             GROUP BY service, host ORDER BY calls DESC, service, host LIMIT 500",
        )
        .bind(tenant)
        .bind(ms_to_dt(from_ms))
        .bind(ms_to_dt(to_ms))
        .fetch_all(&mut *tx)
        .await
        .context("outbound calls")?;
        tx.commit().await?;

        let snapshots = bodies
            .into_iter()
            .filter_map(|body| match serde_json::from_value(body) {
                Ok(snapshot) => Some(snapshot),
                Err(e) => {
                    tracing::warn!(error = %e, "unreadable architecture snapshot");
                    None
                }
            })
            .collect();
        let calls = calls
            .iter()
            .map(|r| {
                Ok(OutboundCalls {
                    service: r.try_get("service")?,
                    host: r.try_get("host")?,
                    calls: r.try_get("calls")?,
                    errors: r.try_get("errors")?,
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok((snapshots, calls))
    }

    async fn tenant_daily_volume(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<Vec<(String, i64, i64)>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        let rows = sqlx::query_as(
            "SELECT tenant_id, floor(EXTRACT(EPOCH FROM ingested_at) / 86400)::bigint AS day, count(*)
             FROM raw_envelopes WHERE ingested_at >= $1 AND ingested_at < $2 GROUP BY tenant_id, day",
        ).bind(ms_to_dt(from_ms)).bind(ms_to_dt(to_ms)).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows)
    }

    async fn production_issues(
        &self,
        tenants: &[String],
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<(String, IssueRow, String)>> {
        self.issue_rows(tenants, from_ms, to_ms, limit, true).await
    }

    async fn upsert_issue_state(
        &self,
        tenant: &str,
        fingerprint: &str,
        status: &str,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO issue_states (tenant_id, fingerprint, status, updated_at) \
             VALUES ($1, $2, $3, now()) \
             ON CONFLICT (tenant_id, fingerprint) \
             DO UPDATE SET status = EXCLUDED.status, updated_at = now()",
        )
        .bind(tenant)
        .bind(fingerprint)
        .bind(status)
        .execute(&self.pool)
        .await
        .context("upsert issue_states")?;
        Ok(())
    }

    async fn metrics_aggregate(&self, q: &MetricsQuery<'_>) -> anyhow::Result<Vec<MetricsRow>> {
        // Value and group expressions are fixed fragments picked by enums. The
        // only caller text (measurement and attribute keys) is checked to be
        // ascii alnum/`_`/`.` before it goes into SQL, same as
        // `breakdown_nested_key`. Numbers go through pg_temp.safe_num so a bad
        // value counts as 0 instead of causing an error.
        let value_expr = metrics_value_to_sql(&q.value)?;
        let group_expr = metrics_group_to_sql(&q.group)?;

        let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("SELECT ");
        qb.push(&group_expr)
            .push(" AS k, count(*)::bigint AS n, ")
            .push("count(*) FILTER (WHERE envelope->'span'->>'status' = 'error')::bigint AS n_err, ")
            .push(format!("coalesce(avg({value_expr}), 0)::float8 AS v_avg, "))
            .push(format!("coalesce(sum({value_expr}), 0)::float8 AS v_sum, "))
            .push(format!(
                "coalesce(percentile_cont(0.5) WITHIN GROUP (ORDER BY {value_expr}), 0)::float8 AS p50, "
            ))
            .push(format!(
                "coalesce(percentile_cont(0.95) WITHIN GROUP (ORDER BY {value_expr}), 0)::float8 AS p95, "
            ))
            .push(format!(
                "coalesce(percentile_cont(0.99) WITHIN GROUP (ORDER BY {value_expr}), 0)::float8 AS p99 "
            ))
            .push("FROM raw_envelopes WHERE tenant_id = ")
            .push_bind(q.tenant.to_string())
            .push(" AND kind = ")
            .push_bind(q.kind.to_string())
            .push(" AND envelope->>'name' = ")
            .push_bind(q.name.to_string())
            .push(" AND ingested_at >= ")
            .push_bind(ms_to_dt(q.from_ms))
            .push(" AND ingested_at < ")
            .push_bind(ms_to_dt(q.to_ms));
        if matches!(q.value, MetricsValue::SpanDurationMs) {
            // Span timing requires both endpoints; rows without them would
            // aggregate as zero-duration noise.
            qb.push(
                " AND envelope->'span'->>'start_time' IS NOT NULL \
                  AND envelope->'span'->>'end_time' IS NOT NULL",
            );
        }
        if let MetricsValue::Measurement(key) = &q.value {
            // The web SDK emits one measurement key per event (e.g. lcp_ms, inp_ms).
            // Without this filter, other events in the same name/kind bucket that
            // lack the key produce safe_num(NULL)=0 values that drag percentiles
            // to zero. Only aggregate rows that actually carry the requested key.
            qb.push(format!(" AND envelope->'measurements' ? '{key}'"));
        }
        qb.push(" GROUP BY 1");
        match q.group {
            // Chronological for charts.
            MetricsGroup::Bucket(_) => qb.push(" ORDER BY k ASC"),
            // Busiest groups first for tables.
            MetricsGroup::Attribute(_) | MetricsGroup::Context(_) => {
                qb.push(" ORDER BY n DESC, k ASC")
            }
        };
        qb.push(" LIMIT ")
            .push_bind(q.limit.clamp(1, MAX_QUERY_LIMIT));

        // statement_timeout and safe_num need to share one transaction, same
        // as in llm_cost.
        let mut tx = self.pool.begin().await.context("metrics begin")?;
        sqlx::query("SET LOCAL statement_timeout = '30s'")
            .execute(&mut *tx)
            .await
            .context("metrics set statement_timeout")?;
        sqlx::query(
            "CREATE OR REPLACE FUNCTION pg_temp.safe_num(t text) RETURNS numeric \
             LANGUAGE sql IMMUTABLE AS $$ \
               SELECT CASE WHEN t ~ '^-?[0-9]+(\\.[0-9]+)?([eE][-+]?[0-9]+)?$' \
                           THEN t::numeric ELSE 0 END $$",
        )
        .execute(&mut *tx)
        .await
        .context("metrics define safe_num")?;

        let rows = qb
            .build()
            .fetch_all(&mut *tx)
            .await
            .context("metrics query")?;
        tx.commit().await.context("metrics commit")?;

        rows.iter()
            .map(|r| {
                Ok(MetricsRow {
                    key: r.try_get("k").context("k")?,
                    count: r.try_get("n").context("n")?,
                    error_count: r.try_get("n_err").context("n_err")?,
                    avg: r.try_get("v_avg").context("v_avg")?,
                    sum: r.try_get("v_sum").context("v_sum")?,
                    p50: r.try_get("p50").context("p50")?,
                    p95: r.try_get("p95").context("p95")?,
                    p99: r.try_get("p99").context("p99")?,
                })
            })
            .collect()
    }

    async fn list_alert_states(&self) -> anyhow::Result<Vec<AlertStateRow>> {
        let rows: Vec<PgRow> = sqlx::query(
            "SELECT rule_id, tenant_id, status, \
                EXTRACT(EPOCH FROM since)::bigint * 1000 AS since_ms, \
                last_value, \
                EXTRACT(EPOCH FROM last_eval)::bigint * 1000 AS last_eval_ms, \
                EXTRACT(EPOCH FROM last_notified)::bigint * 1000 AS last_notified_ms, \
                title, severity, runbook_url, threshold, comparison \
             FROM alert_states \
             ORDER BY status DESC, since DESC",
        )
        .fetch_all(&self.pool)
        .await
        .context("list alert_states")?;

        rows.iter()
            .map(|r| {
                Ok(AlertStateRow {
                    rule_id: r.try_get("rule_id").context("rule_id")?,
                    tenant_id: r.try_get("tenant_id").context("tenant_id")?,
                    status: r.try_get("status").context("status")?,
                    since_ms: r.try_get("since_ms").context("since_ms")?,
                    last_value: r.try_get("last_value").context("last_value")?,
                    last_eval_ms: r.try_get("last_eval_ms").context("last_eval_ms")?,
                    last_notified_ms: r
                        .try_get::<Option<i64>, _>("last_notified_ms")
                        .context("last_notified_ms")?,
                    title: r.try_get("title").context("title")?,
                    severity: r.try_get("severity").context("severity")?,
                    runbook_url: r.try_get("runbook_url").context("runbook_url")?,
                    threshold: r.try_get("threshold").context("threshold")?,
                    comparison: r.try_get("comparison").context("comparison")?,
                })
            })
            .collect()
    }

    async fn upsert_alert_state(&self, row: &AlertStateRow) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO alert_states \
                (rule_id, tenant_id, status, since, last_value, last_eval, last_notified, \
                 title, severity, runbook_url, threshold, comparison) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT (rule_id) DO UPDATE SET \
                tenant_id = EXCLUDED.tenant_id, \
                status = EXCLUDED.status, \
                since = EXCLUDED.since, \
                last_value = EXCLUDED.last_value, \
                last_eval = EXCLUDED.last_eval, \
                last_notified = EXCLUDED.last_notified, \
                title = EXCLUDED.title, \
                severity = EXCLUDED.severity, \
                runbook_url = EXCLUDED.runbook_url, \
                threshold = EXCLUDED.threshold, \
                comparison = EXCLUDED.comparison",
        )
        .bind(&row.rule_id)
        .bind(&row.tenant_id)
        .bind(&row.status)
        .bind(ms_to_dt(row.since_ms))
        .bind(row.last_value)
        .bind(ms_to_dt(row.last_eval_ms))
        .bind(row.last_notified_ms.map(ms_to_dt))
        .bind(&row.title)
        .bind(&row.severity)
        .bind(&row.runbook_url)
        .bind(row.threshold)
        .bind(&row.comparison)
        .execute(&self.pool)
        .await
        .context("upsert alert_states")?;
        Ok(())
    }

    async fn get_notify_cursor(&self, channel: &str) -> anyhow::Result<Option<i64>> {
        let cursor: Option<i64> =
            sqlx::query_scalar("SELECT cursor_ms FROM notify_cursors WHERE channel = $1")
                .bind(channel)
                .fetch_optional(&self.pool)
                .await
                .context("get notify_cursors")?;
        Ok(cursor)
    }

    async fn set_notify_cursor(&self, channel: &str, cursor_ms: i64) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO notify_cursors (channel, cursor_ms, updated_at) \
             VALUES ($1, $2, now()) \
             ON CONFLICT (channel) \
             DO UPDATE SET cursor_ms = EXCLUDED.cursor_ms, updated_at = now()",
        )
        .bind(channel)
        .bind(cursor_ms)
        .execute(&self.pool)
        .await
        .context("set notify_cursors")?;
        Ok(())
    }

    /// Every read here is an index probe on `idx_re_tenant_kind_ingested`
    /// (`tenant_id, kind, ingested_at`), never a heap scan:
    ///
    /// - The outer recursive CTE is a loose index scan over distinct
    ///   `tenant_id`s (Postgres has no native skip scan; this is the standard
    ///   emulation and costs one probe per tenant).
    /// - Per tenant, the inner recursive CTE does the same over `kind`, and
    ///   each `(tenant, kind)` pair then takes its first/last `ingested_at`
    ///   from the index ends and its trailing-window count from a bounded
    ///   range scan.
    ///
    /// The old `GROUP BY tenant_id` over the whole table read the entire heap
    /// (minutes at a few million rows) and an exact all-time `count(*)` per
    /// tenant was no better, because recently written pages are not yet
    /// all-visible and force a heap fetch per row. The trailing-window count
    /// is what makes this bounded; see [`TenantSummary::count`].
    async fn list_tenants(&self) -> anyhow::Result<Vec<TenantSummary>> {
        let window_start = Utc::now() - chrono::Duration::milliseconds(TENANT_COUNT_WINDOW_MS);
        let rows: Vec<PgRow> = sqlx::query(
            "WITH RECURSIVE t AS (
                (SELECT tenant_id FROM raw_envelopes ORDER BY tenant_id LIMIT 1)
                UNION ALL
                SELECT (SELECT r.tenant_id FROM raw_envelopes r
                         WHERE r.tenant_id > t.tenant_id ORDER BY r.tenant_id LIMIT 1)
                FROM t WHERE t.tenant_id IS NOT NULL
            )
            SELECT t.tenant_id,
                   mm.c,
                   EXTRACT(EPOCH FROM mm.first_seen)::bigint * 1000 AS first_ms,
                   EXTRACT(EPOCH FROM mm.last_seen)::bigint * 1000 AS last_ms
            FROM t
            CROSS JOIN LATERAL (
                WITH RECURSIVE kk AS (
                    (SELECT kind FROM raw_envelopes WHERE tenant_id = t.tenant_id ORDER BY kind LIMIT 1)
                    UNION ALL
                    SELECT (SELECT r.kind FROM raw_envelopes r
                             WHERE r.tenant_id = t.tenant_id AND r.kind > kk.kind
                             ORDER BY r.kind LIMIT 1)
                    FROM kk WHERE kk.kind IS NOT NULL
                )
                SELECT COALESCE(SUM((SELECT count(*) FROM raw_envelopes r
                                      WHERE r.tenant_id = t.tenant_id AND r.kind = kk.kind
                                        AND r.ingested_at >= $1)), 0)::bigint AS c,
                       MIN((SELECT r.ingested_at FROM raw_envelopes r
                             WHERE r.tenant_id = t.tenant_id AND r.kind = kk.kind
                             ORDER BY r.ingested_at ASC LIMIT 1)) AS first_seen,
                       MAX((SELECT r.ingested_at FROM raw_envelopes r
                             WHERE r.tenant_id = t.tenant_id AND r.kind = kk.kind
                             ORDER BY r.ingested_at DESC LIMIT 1)) AS last_seen
                FROM kk WHERE kk.kind IS NOT NULL
            ) mm
            WHERE t.tenant_id IS NOT NULL
            ORDER BY mm.c DESC, mm.last_seen DESC",
        )
        .bind(window_start)
        .fetch_all(&self.pool)
        .await
        .context("list_tenants query")?;

        rows.iter()
            .map(|r| {
                Ok(TenantSummary {
                    tenant_id: r.try_get("tenant_id").context("tenant_id")?,
                    count: r.try_get("c").context("c")?,
                    first_seen_ms: r.try_get("first_ms").context("first_ms")?,
                    last_seen_ms: r.try_get("last_ms").context("last_ms")?,
                })
            })
            .collect()
    }

    async fn recent_rejections(&self, limit: i64) -> anyhow::Result<Vec<RejectionRow>> {
        let rows: Vec<PgRow> = sqlx::query(
            "SELECT
                tenant_id, kind, name, reason, signal_id,
                distinct_combos, attribute_keys,
                EXTRACT(EPOCH FROM rejected_at)::bigint * 1000 AS rejected_at_ms
             FROM raw_envelopes_rejections
             ORDER BY rejected_at DESC
             LIMIT $1",
        )
        .bind(limit.clamp(1, MAX_QUERY_LIMIT))
        .fetch_all(&self.pool)
        .await
        .context("recent_rejections query")?;

        rows.iter()
            .map(|r| {
                Ok(RejectionRow {
                    tenant_id: r.try_get("tenant_id").context("tenant_id")?,
                    kind: r.try_get("kind").context("kind")?,
                    name: r.try_get("name").context("name")?,
                    reason: r.try_get("reason").context("reason")?,
                    signal_id: r.try_get("signal_id").context("signal_id")?,
                    distinct_combos: r.try_get("distinct_combos").context("distinct_combos")?,
                    attribute_keys: r.try_get("attribute_keys").context("attribute_keys")?,
                    rejected_at_ms: r.try_get("rejected_at_ms").context("rejected_at_ms")?,
                })
            })
            .collect()
    }

    async fn recent_scrub_events(&self, limit: i64) -> anyhow::Result<Vec<ScrubEventSummaryRow>> {
        let rows: Vec<PgRow> = sqlx::query(
            "SELECT
                tenant_id, kind, signal_id, rule_label, hits,
                EXTRACT(EPOCH FROM occurred_at)::bigint * 1000 AS occurred_at_ms
             FROM raw_envelopes_scrub_events
             ORDER BY occurred_at DESC
             LIMIT $1",
        )
        .bind(limit.clamp(1, MAX_QUERY_LIMIT))
        .fetch_all(&self.pool)
        .await
        .context("recent_scrub_events query")?;

        rows.iter()
            .map(|r| {
                let hits: i32 = r.try_get("hits").context("hits")?;
                Ok(ScrubEventSummaryRow {
                    tenant_id: r.try_get("tenant_id").context("tenant_id")?,
                    kind: r.try_get("kind").context("kind")?,
                    signal_id: r.try_get("signal_id").context("signal_id")?,
                    rule_label: r.try_get("rule_label").context("rule_label")?,
                    hits: hits as i64,
                    occurred_at_ms: r.try_get("occurred_at_ms").context("occurred_at_ms")?,
                })
            })
            .collect()
    }
}

/// Append the shared `WHERE` clause for an [`EnvelopeQuery`] onto a builder.
/// Every filter value is a bound parameter; attribute paths are whitelisted.
fn push_filters(qb: &mut QueryBuilder<Postgres>, q: &EnvelopeQuery) -> anyhow::Result<()> {
    qb.push(" WHERE 1 = 1");
    if let Some(tenant) = &q.tenant_id {
        qb.push(" AND tenant_id = ").push_bind(tenant.clone());
    }
    for excluded in &q.tenant_exclusions {
        qb.push(" AND tenant_id <> ").push_bind(excluded.clone());
    }
    if let Some(kind) = &q.kind {
        qb.push(" AND kind = ").push_bind(kind.clone());
    }
    if q.report_only {
        qb.push(" AND (kind <> 'event' OR lower(coalesce(envelope->>'name','')) <> ALL(")
            .push_bind(crate::store::AUTOMATIC_EVENTS)
            .push("))");
    }
    if let Some(name) = &q.name {
        qb.push(" AND envelope->>'name' = ").push_bind(name.clone());
    }
    if let Some(from_ms) = q.from_ms {
        qb.push(" AND ingested_at >= ").push_bind(ms_to_dt(from_ms));
    }
    if let Some(to_ms) = q.to_ms {
        qb.push(" AND ingested_at < ").push_bind(ms_to_dt(to_ms));
    }
    for (path, value) in &q.attribute_filters {
        let expr = attr_path_to_sql(path)?;
        qb.push(" AND ")
            .push(expr)
            .push(" = ")
            .push_bind(value.clone());
    }
    Ok(())
}

/// Map a whitelisted JSON path to a safe `raw_envelopes.envelope` SQL expression.
/// Rejects any path outside the allowlist so no caller-supplied text reaches SQL.
fn attr_path_to_sql(path: &str) -> anyhow::Result<String> {
    match path {
        "resource.service_name" => Ok(AI_SERVICE.to_string()),
        "resource.service_version" => Ok(AI_RELEASE.to_string()),
        "ai_issue_fingerprint" => Ok(format!(
            "(CASE WHEN {AI_GENERATION} AND {AI_OUTCOME} = 'failure' THEN {} END)",
            ai_issue_fingerprint_sql()
        )),
        "name" => Ok("envelope->>'name'".to_string()),
        "severity" => Ok("envelope->>'severity'".to_string()),
        "identity.distinct_id" => Ok("envelope->'identity'->>'distinct_id'".to_string()),
        "trace_context.trace_id" => Ok("envelope->'trace_context'->>'trace_id'".to_string()),
        "identity.session_id" => Ok("envelope->'identity'->>'session_id'".to_string()),
        other => {
            if let Some(key) = other.strip_prefix("attributes.") {
                let valid = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                if valid {
                    Ok(format!("envelope->'attributes'->>'{key}'"))
                } else {
                    anyhow::bail!("invalid attribute filter key: {path}")
                }
            } else {
                anyhow::bail!("unsupported attribute filter path: {path}")
            }
        }
    }
}

/// Map an allowlisted breakdown dimension to a safe SQL expression over
/// `raw_envelopes`. Bare columns (`kind`, `source`, `received_via`) resolve to
/// the column; `name`/`category` resolve to top-level JSON fields;
/// `attributes.<key>` resolves to a nested JSON path with an alnum/_/. key.
/// Identity dimensions and any unknown path are rejected so per-identity values
/// can never be grouped on, and no caller text reaches SQL.
fn breakdown_dim_to_sql(dim: &str) -> anyhow::Result<&'static str> {
    match dim {
        "page_path" => Ok(PAGE_PATH),
        "name" => Ok("coalesce(envelope->>'name', '')"),
        "category" => Ok("coalesce(envelope->>'category', '')"),
        "kind" => Ok("kind"),
        "source" => Ok("coalesce(source, '')"),
        "received_via" => Ok("coalesce(received_via, '')"),
        _ => Err(anyhow::anyhow!("unsupported breakdown dimension: {dim}")),
    }
}

/// Map an [`LlmCostDim`] to a fixed SQL group expression over an LLM
/// envelope's attributes. Because it's an enum, no caller text reaches SQL.
/// Each ai.* key falls back to `body`, because early emitters (rust-blog) put
/// those fields there. The fallback keeps that old data groupable.
fn llm_cost_dim_to_sql(dim: LlmCostDim) -> &'static str {
    match dim {
        LlmCostDim::Model => {
            "coalesce(envelope->'attributes'->>'ai.model', envelope->'body'->>'ai.model', '')"
        }
        LlmCostDim::Provider => {
            "coalesce(envelope->'attributes'->>'ai.provider', envelope->'body'->>'ai.provider', '')"
        }
        LlmCostDim::ModelProvider => {
            "concat_ws('|', coalesce(envelope->'attributes'->>'ai.provider', envelope->'body'->>'ai.provider', ''), \
             coalesce(envelope->'attributes'->>'ai.model', envelope->'body'->>'ai.model', ''))"
        }
        LlmCostDim::Operation => {
            "coalesce(envelope->'attributes'->>'ai.operation', envelope->'body'->>'ai.operation', '')"
        }
        LlmCostDim::Day => "to_char(date_trunc('day', ingested_at), 'YYYY-MM-DD')",
    }
}

/// Split a nested `<root>.<key>` breakdown dim into `(json_root, key)`. The
/// root is a fixed, allowlisted SQL fragment and the key is a bound parameter.
/// Allowed roots are `attributes` and `context` (the browser SDK puts
/// `pathname`/`referrer` under `context`). `identity` and every other root are
/// rejected, so nobody can group on per-identity values. Empty or invalid keys
/// are rejected too.
fn breakdown_nested_key(dim: &str) -> Option<anyhow::Result<(&'static str, &str)>> {
    let (root, key) = if let Some(k) = dim.strip_prefix("attributes.") {
        ("attributes", k)
    } else {
        let k = dim.strip_prefix("context.")?;
        ("context", k)
    };
    let valid = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    Some(if valid {
        Ok((root, key))
    } else {
        Err(anyhow::anyhow!("invalid breakdown attribute key: {dim}"))
    })
}

/// Is a caller-supplied JSON key safe to put inside a `->>'key'` expression?
/// Same rule as `breakdown_nested_key`: non-empty, ascii alnum/`_`/`.` only.
/// Quotes and other SQL characters can never get through.
fn valid_json_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// Map a [`MetricsValue`] to its SQL expression. The enum gates the shape;
/// measurement keys are validated before interpolation.
fn metrics_value_to_sql(value: &MetricsValue) -> anyhow::Result<String> {
    match value {
        MetricsValue::SpanDurationMs => Ok("(pg_temp.safe_num(envelope->'span'->>'end_time') - \
             pg_temp.safe_num(envelope->'span'->>'start_time'))"
            .to_string()),
        MetricsValue::Measurement(key) => {
            if valid_json_key(key) {
                Ok(format!(
                    "pg_temp.safe_num(envelope->'measurements'->>'{key}')"
                ))
            } else {
                anyhow::bail!("invalid measurement key: {key}")
            }
        }
    }
}

/// Map a [`MetricsGroup`] to its SQL group expression. Buckets emit epoch-ms
/// strings so the console can plot keys directly; attribute keys are
/// validated before interpolation.
fn metrics_group_to_sql(group: &MetricsGroup) -> anyhow::Result<String> {
    match group {
        MetricsGroup::Attribute(key) => {
            if valid_json_key(key) {
                Ok(format!("coalesce(envelope->'attributes'->>'{key}', '')"))
            } else {
                anyhow::bail!("invalid attribute key: {key}")
            }
        }
        // Keys come from the handler's closed allowlist; re-validate anyway so
        // no other caller can smuggle text into SQL.
        MetricsGroup::Context(key) => {
            if valid_json_key(key) {
                Ok(format!("coalesce(envelope->'context'->>'{key}', '')"))
            } else {
                anyhow::bail!("invalid context key: {key}")
            }
        }
        MetricsGroup::Bucket(b) => {
            let unit = time_bucket_unit(*b);
            Ok(format!(
                "(EXTRACT(EPOCH FROM date_trunc('{unit}', ingested_at))::bigint * 1000)::text"
            ))
        }
    }
}

/// Run sqlx migrations from the embedded directory. Call once at startup.
///
/// If a migration file was modified after being applied (checksum mismatch),
/// the checksums in `_sqlx_migrations` are updated to match the current files
/// before retrying. This handles cases where an applied migration is edited
/// for correctness (e.g. removing CONCURRENTLY) without a data-schema change.
///
/// Services deploy one at a time, so an older image can meet a database that a
/// newer one already upgraded. It warns and continues, which means every
/// migration must stay readable by the previous release. A gap among the
/// migrations this image should know is still an error.
pub async fn run_migrations(pool: &PgPool) -> anyhow::Result<()> {
    let mut migrator = sqlx::migrate!("../migrations/postgres");
    if let Some(version) = newer_release_applied(pool, &migrator).await? {
        tracing::warn!(
            version,
            "migration {version} was previously applied but is missing in the resolved migrations; \
             the database is newer than this image, continuing"
        );
        migrator.set_ignore_missing(true);
    }
    match migrator.run(pool).await {
        Ok(_) => Ok(()),
        Err(e)
            if e.to_string()
                .contains("was previously applied but has been modified") =>
        {
            tracing::warn!(
                error = %e,
                "migration checksum mismatch — repairing _sqlx_migrations and retrying"
            );
            repair_migration_checksums(pool)
                .await
                .context("repair migration checksums")?;
            migrator
                .run(pool)
                .await
                .context("run Postgres migrations (post-repair)")
        }
        Err(e) => Err(anyhow::Error::from(e)).context("run Postgres migrations"),
    }
}

/// The latest applied migration this image has never heard of, if that is the
/// only difference. Checked before running, because sqlx reports a missing
/// migration without releasing its advisory lock, and a retry would wait on it.
async fn newer_release_applied(
    pool: &PgPool,
    migrator: &sqlx::migrate::Migrator,
) -> anyhow::Result<Option<i64>> {
    let started: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await
        .context("look for applied migrations")?;
    if !started {
        return Ok(None);
    }
    let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations")
        .fetch_all(pool)
        .await
        .context("read applied migrations")?;
    let newest = migrator.iter().map(|m| m.version).max().unwrap_or(0);
    let gap = applied
        .iter()
        .any(|v| *v <= newest && !migrator.version_exists(*v));
    Ok(applied.into_iter().max().filter(|v| *v > newest && !gap))
}

/// Update `_sqlx_migrations` checksums for any applied migrations whose file
/// content has changed. Only touches rows where the checksum actually differs,
/// so this is a no-op once the repair has been applied.
async fn repair_migration_checksums(pool: &PgPool) -> anyhow::Result<()> {
    let migrator = sqlx::migrate!("../migrations/postgres");
    for m in migrator.migrations.iter() {
        let checksum: Vec<u8> = m.checksum.as_ref().to_vec();
        let rows_fixed = sqlx::query(
            "UPDATE _sqlx_migrations \
             SET checksum = $1 \
             WHERE version = $2 AND success = true AND checksum != $1",
        )
        .bind(&checksum)
        .bind(m.version)
        .execute(pool)
        .await
        .with_context(|| format!("repair checksum for migration {}", m.version))?
        .rows_affected();
        if rows_fixed > 0 {
            tracing::info!(version = m.version, "repaired checksum for migration");
        }
    }
    Ok(())
}

/// Postgres `text` and `jsonb` can't hold U+0000, so an insert containing one
/// fails outright. Clients can send it, so we swap it for U+FFFD (the
/// "unknown character" mark) rather than lose the whole row.
fn strip_nul(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\0') {
        std::borrow::Cow::Owned(s.replace('\0', "\u{FFFD}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// [`strip_nul`] for every string and object key inside a JSON value.
fn strip_nul_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) if s.contains('\0') => *s = strip_nul(s).into_owned(),
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_nul_json),
        serde_json::Value::Object(map) if map.keys().any(|k| k.contains('\0')) => {
            let old = std::mem::take(map);
            for (k, mut val) in old {
                strip_nul_json(&mut val);
                map.insert(strip_nul(&k).into_owned(), val);
            }
        }
        serde_json::Value::Object(map) => map.values_mut().for_each(strip_nul_json),
        _ => {}
    }
}

/// The `date_trunc` unit for a bucket. Always a fixed word, so it's safe to
/// put straight into SQL.
fn time_bucket_unit(bucket: TimeBucket) -> &'static str {
    match bucket {
        TimeBucket::Minute => "minute",
        TimeBucket::Hour => "hour",
        TimeBucket::Day => "day",
    }
}

fn ms_to_dt(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

/// Turn a `day`|`week` granularity into its `date_trunc` unit. The result is a
/// fixed string, so it's safe to put straight into SQL. Anything else is an
/// error, so an unknown granularity becomes a 4xx and never reaches SQL.
fn granularity_trunc(granularity: &str) -> anyhow::Result<&'static str> {
    match granularity {
        "day" => Ok("day"),
        "week" => Ok("week"),
        other => anyhow::bail!("unsupported stickiness granularity: {other}"),
    }
}

/// Push the shared `activity` CTE for stickiness: the distinct `(identity,
/// period)` pairs for one tenant/window, optionally filtered to one event.
/// `trunc_unit` is a validated static literal (see [`granularity_trunc`]); every
/// caller value is bound. Leaves the builder positioned right after the CTE so
/// the caller can append its own aggregation (`, per_user AS …` or `SELECT …`).
fn push_stickiness_activity(
    qb: &mut QueryBuilder<Postgres>,
    trunc_unit: &str,
    q: &StickinessQuery<'_>,
) {
    qb.push(
        "WITH activity AS MATERIALIZED (\
           SELECT coalesce('u:' || nullif(envelope->'identity'->>'distinct_id',''), 'a:' || nullif(envelope->'identity'->>'anonymous_id','')) AS uid, \
                  date_trunc('",
    )
    .push(trunc_unit)
    .push(
        "', ingested_at AT TIME ZONE 'UTC') AS period \
           FROM raw_envelopes \
           WHERE tenant_id = ",
    )
    .push_bind(q.tenant.to_string())
    .push(" AND kind = 'event' AND ingested_at >= ")
    .push_bind(ms_to_dt(q.from_ms))
    .push(" AND ingested_at < ")
    .push_bind(ms_to_dt(q.to_ms))
    .push(" AND coalesce(nullif(envelope->'identity'->>'distinct_id',''),envelope->'identity'->>'anonymous_id','') <> '' AND (")
    .push_bind(q.event.is_none())
    .push(" AND lower(coalesce(envelope->>'name','')) <> ALL(").push_bind(crate::store::AUTOMATIC_EVENTS).push(")")
    .push(" OR envelope->>'name' = ")
    .push_bind(q.event.unwrap_or("").to_string())
    .push(") GROUP BY 1, 2) ");
}

#[cfg(test)]
mod tests {
    use super::{
        attr_path_to_sql, breakdown_dim_to_sql, breakdown_nested_key, llm_cost_dim_to_sql,
    };
    use crate::store::LlmCostDim;

    #[test]
    fn granularity_trunc_allowlists_day_and_week() {
        // The granularity resolves to a static date_trunc literal; anything else
        // errors before SQL is built, so the unit is safe to inline.
        assert_eq!(super::granularity_trunc("day").unwrap(), "day");
        assert_eq!(super::granularity_trunc("week").unwrap(), "week");
        assert!(super::granularity_trunc("month").is_err());
        assert!(super::granularity_trunc("day'); DROP TABLE raw_envelopes; --").is_err());
    }

    #[test]
    fn llm_cost_dim_maps_to_static_expr() {
        // Each variant maps to a fixed fragment. Caller text can't get in, so
        // group_by can't be used for SQL injection. Model/provider/operation
        // fall back to body for older emitters.
        assert_eq!(
            llm_cost_dim_to_sql(LlmCostDim::Model),
            "coalesce(envelope->'attributes'->>'ai.model', envelope->'body'->>'ai.model', '')"
        );
        assert_eq!(
            llm_cost_dim_to_sql(LlmCostDim::Provider),
            "coalesce(envelope->'attributes'->>'ai.provider', envelope->'body'->>'ai.provider', '')"
        );
        assert!(llm_cost_dim_to_sql(LlmCostDim::ModelProvider).contains("concat_ws('|'"));
        assert!(llm_cost_dim_to_sql(LlmCostDim::Operation).contains("ai.operation"));
        assert!(llm_cost_dim_to_sql(LlmCostDim::Day).contains("date_trunc('day'"));
    }

    #[test]
    fn metrics_value_validates_measurement_keys() {
        use super::metrics_value_to_sql;
        use crate::store::MetricsValue;
        assert!(metrics_value_to_sql(&MetricsValue::SpanDurationMs)
            .unwrap()
            .contains("span"));
        assert_eq!(
            metrics_value_to_sql(&MetricsValue::Measurement("latency_ms".into())).unwrap(),
            "pg_temp.safe_num(envelope->'measurements'->>'latency_ms')"
        );
        // Injection shapes are rejected before any SQL is built.
        assert!(
            metrics_value_to_sql(&MetricsValue::Measurement("x'; DROP TABLE--".into())).is_err()
        );
        assert!(metrics_value_to_sql(&MetricsValue::Measurement("".into())).is_err());
    }

    #[test]
    fn metrics_group_validates_attribute_keys_and_buckets() {
        use super::metrics_group_to_sql;
        use crate::store::{MetricsGroup, TimeBucket};
        assert_eq!(
            metrics_group_to_sql(&MetricsGroup::Attribute("http.route".into())).unwrap(),
            "coalesce(envelope->'attributes'->>'http.route', '')"
        );
        assert!(metrics_group_to_sql(&MetricsGroup::Attribute("a' OR '1'='1".into())).is_err());
        let hour = metrics_group_to_sql(&MetricsGroup::Bucket(TimeBucket::Hour)).unwrap();
        assert!(hour.contains("date_trunc('hour'"));
        assert!(hour.contains("* 1000"));
    }

    #[test]
    fn breakdown_dim_allows_known_dimensions() {
        assert_eq!(
            breakdown_dim_to_sql("name").unwrap(),
            "coalesce(envelope->>'name', '')"
        );
        assert_eq!(
            breakdown_dim_to_sql("category").unwrap(),
            "coalesce(envelope->>'category', '')"
        );
        assert_eq!(breakdown_dim_to_sql("kind").unwrap(), "kind");
        assert_eq!(
            breakdown_dim_to_sql("source").unwrap(),
            "coalesce(source, '')"
        );
        assert_eq!(
            breakdown_dim_to_sql("received_via").unwrap(),
            "coalesce(received_via, '')"
        );
    }

    #[test]
    fn breakdown_dim_rejects_identity_and_unknown() {
        assert!(breakdown_dim_to_sql("identity.distinct_id").is_err());
        assert!(breakdown_dim_to_sql("identity.session_id").is_err());
        assert!(breakdown_dim_to_sql("envelope").is_err());
        assert!(breakdown_dim_to_sql("tenant_id").is_err());
        assert!(breakdown_dim_to_sql("name'; DROP TABLE raw_envelopes--").is_err());
    }

    #[test]
    fn breakdown_nested_key_validates_attributes_and_context() {
        assert_eq!(
            breakdown_nested_key("attributes.browser").unwrap().unwrap(),
            ("attributes", "browser")
        );
        // context.* is the shape the browser SDK uses for pathname/referrer.
        assert_eq!(
            breakdown_nested_key("context.pathname").unwrap().unwrap(),
            ("context", "pathname")
        );
        assert_eq!(
            breakdown_nested_key("context.referrer").unwrap().unwrap(),
            ("context", "referrer")
        );
        // Static/unknown roots are not handled here; identity.* is never allowed
        // as a breakdown dimension.
        assert!(breakdown_nested_key("name").is_none());
        assert!(breakdown_nested_key("identity.distinct_id").is_none());
        // Invalid keys are rejected, not silently passed.
        assert!(breakdown_nested_key("context.x' OR '1'='1")
            .unwrap()
            .is_err());
        assert!(breakdown_nested_key("attributes.").unwrap().is_err());
    }

    #[test]
    fn attr_path_allows_known_top_level_paths() {
        assert_eq!(attr_path_to_sql("name").unwrap(), "envelope->>'name'");
        assert_eq!(
            attr_path_to_sql("severity").unwrap(),
            "envelope->>'severity'"
        );
        assert_eq!(
            attr_path_to_sql("identity.distinct_id").unwrap(),
            "envelope->'identity'->>'distinct_id'"
        );
    }

    #[test]
    fn attr_path_allows_whitelisted_attribute_keys() {
        assert_eq!(
            attr_path_to_sql("attributes.browser").unwrap(),
            "envelope->'attributes'->>'browser'"
        );
        assert_eq!(
            attr_path_to_sql("attributes.utm_source").unwrap(),
            "envelope->'attributes'->>'utm_source'"
        );
    }

    #[test]
    fn attr_path_rejects_injection_and_unknown_paths() {
        assert!(attr_path_to_sql("attributes.x' OR '1'='1").is_err());
        assert!(attr_path_to_sql("attributes.").is_err());
        assert!(attr_path_to_sql("envelope").is_err());
        assert!(attr_path_to_sql("tenant_id").is_err());
        assert!(attr_path_to_sql("").is_err());
    }
}
