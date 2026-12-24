//! An in-memory `RawStore` for tests. Only built with the `test-support`
//! feature, so none of this ends up in a production binary.
//!
//! It really stores what you insert, and answers the simple reads
//! (`get_envelope`, `query_envelopes`) from those rows. The analytics queries
//! (funnels, retention, ...) return empty results: those are SQL and are tested
//! against a real Postgres in `tests/pg_store.rs` instead.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Mutex;

use crate::raw_row::{RawEnvelopeRejectionRow, RawEnvelopeRow, ScrubEventRow};
use crate::store::{
    AlertStateRow, BreakdownMeasure, BugRow, DimensionsResult, EnvelopeQuery, EnvelopeRow, GroupBy,
    GroupCount, IssueRow, LlmCostDim, LlmCostRow, MetricsQuery, MetricsRow, RawStore, RejectionRow,
    RetentionCohort, RetentionQuery, ScrubEventSummaryRow, SortOrder, StickinessQuery,
    StickinessResult, TenantSummary, TimeBucket,
};

#[derive(Clone, Default)]
pub struct MemoryStore {
    rows: Arc<Mutex<Vec<RawEnvelopeRow>>>,
    list_tenants_calls: Arc<AtomicUsize>,
    /// Pretend `list_tenants` is slow, like the real full-table query.
    list_tenants_delay: Duration,
    last_aggregate_query: Arc<Mutex<Option<EnvelopeQuery>>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make `list_tenants` take `delay`, to test code that guards a slow query.
    pub fn with_list_tenants_delay(mut self, delay: Duration) -> Self {
        self.list_tenants_delay = delay;
        self
    }

    /// How many times `list_tenants` has been called.
    pub fn list_tenants_calls(&self) -> usize {
        self.list_tenants_calls.load(Ordering::SeqCst)
    }

    /// The query the most recent `aggregate_envelopes` call received.
    pub async fn last_aggregate_query(&self) -> Option<EnvelopeQuery> {
        self.last_aggregate_query.lock().await.clone()
    }

    /// Every row written so far, oldest first.
    pub async fn rows(&self) -> Vec<RawEnvelopeRow> {
        self.rows.lock().await.clone()
    }

    pub async fn write_count(&self) -> usize {
        self.rows.lock().await.len()
    }

    pub async fn count_by_kind(&self, kind: &str) -> usize {
        self.rows
            .lock()
            .await
            .iter()
            .filter(|r| r.kind == kind)
            .count()
    }

    /// The most recently written envelope, parsed.
    pub async fn last_envelope(&self) -> Option<serde_json::Value> {
        let rows = self.rows.lock().await;
        serde_json::from_str(&rows.last()?.envelope).ok()
    }

    /// Insert a row directly, e.g. to seed data for a query test.
    pub async fn seed(&self, tenant: &str, kind: &str, envelope: serde_json::Value) {
        let signal_id = envelope["signal_id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.rows.lock().await.push(RawEnvelopeRow {
            tenant_id: tenant.to_string(),
            ingested_at_ms: chrono::Utc::now().timestamp_millis(),
            signal_id,
            kind: kind.to_string(),
            envelope: envelope.to_string(),
            source: "own".to_string(),
            source_event_id: String::new(),
            received_via: "sdk".to_string(),
        });
    }
}

fn to_envelope_row(r: &RawEnvelopeRow) -> EnvelopeRow {
    EnvelopeRow {
        tenant_id: r.tenant_id.clone(),
        signal_id: r.signal_id.clone(),
        kind: r.kind.clone(),
        ingested_at_ms: r.ingested_at_ms,
        envelope: r.envelope.clone(),
    }
}

#[async_trait]
impl RawStore for MemoryStore {
    async fn ping(&self) -> anyhow::Result<()> {
        Ok(())
    }

    async fn insert_raw(&self, row: &RawEnvelopeRow) -> anyhow::Result<()> {
        let mut rows = self.rows.lock().await;
        // Same rule as Postgres: (tenant_id, signal_id) is unique.
        if !rows
            .iter()
            .any(|r| r.tenant_id == row.tenant_id && r.signal_id == row.signal_id)
        {
            rows.push(row.clone());
        }
        Ok(())
    }

    async fn insert_rejection(&self, _row: &RawEnvelopeRejectionRow) -> anyhow::Result<()> {
        Ok(())
    }

    async fn insert_scrub_events(&self, _rows: &[ScrubEventRow]) -> anyhow::Result<()> {
        Ok(())
    }

    async fn get_envelope(
        &self,
        tenant_id: Option<&str>,
        signal_id: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let rows = self.rows.lock().await;
        let found = rows
            .iter()
            .find(|r| r.signal_id == signal_id && tenant_id.map_or(true, |t| r.tenant_id == t));
        Ok(found.and_then(|r| serde_json::from_str(&r.envelope).ok()))
    }

    async fn query_envelopes(&self, q: &EnvelopeQuery) -> anyhow::Result<Vec<EnvelopeRow>> {
        let rows = self.rows.lock().await;
        let mut out: Vec<EnvelopeRow> = rows
            .iter()
            .filter(|r| q.tenant_id.as_deref().map_or(true, |t| r.tenant_id == t))
            .filter(|r| !q.tenant_exclusions.contains(&r.tenant_id))
            .filter(|r| q.kind.as_deref().map_or(true, |k| r.kind == k))
            .filter(|r| q.from_ms.map_or(true, |from| r.ingested_at_ms >= from))
            .filter(|r| q.to_ms.map_or(true, |to| r.ingested_at_ms < to))
            .filter(|r| {
                if q.name.is_none() && q.attribute_filters.is_empty() && !q.report_only {
                    return true;
                }
                let env: serde_json::Value = serde_json::from_str(&r.envelope).unwrap_or_default();
                if q.report_only
                    && r.kind == "event"
                    && crate::store::AUTOMATIC_EVENTS.contains(
                        &env["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_ascii_lowercase()
                            .as_str(),
                    )
                {
                    return false;
                }
                q.name.as_deref().map_or(true, |name| env["name"] == name)
                    && q.attribute_filters.iter().all(|(path, expected)| {
                        let value = match path.strip_prefix("attributes.") {
                            Some(key) => &env["attributes"][key],
                            None => path.split('.').fold(&env, |value, key| &value[key]),
                        };
                        match value {
                            serde_json::Value::Null => false,
                            serde_json::Value::String(s) => s == expected,
                            serde_json::Value::Bool(b) => {
                                expected == if *b { "true" } else { "false" }
                            }
                            serde_json::Value::Number(n) => expected
                                .parse::<serde_json::Number>()
                                .is_ok_and(|expected| n == &expected),
                            _ => false,
                        }
                    })
            })
            .map(to_envelope_row)
            .collect();
        if matches!(q.order, SortOrder::Newest) {
            out.reverse();
        }
        let offset = q.offset.max(0) as usize;
        let limit = q.limit.max(0) as usize;
        Ok(out.into_iter().skip(offset).take(limit).collect())
    }

    async fn eval_summary(
        &self,
        window: &crate::store::EvalWindow,
    ) -> anyhow::Result<crate::store::EvalSummary> {
        let mut summary = crate::store::EvalSummary::default();
        for row in self.rows.lock().await.iter() {
            if row.kind != "eval"
                || !(window.from_ms..window.to_ms).contains(&row.ingested_at_ms)
                || window.tenant.as_ref().is_some_and(|t| t != &row.tenant_id)
            {
                continue;
            }
            let env: serde_json::Value = serde_json::from_str(&row.envelope)?;
            let attrs = &env["attributes"];
            if window.suite.as_ref().is_some_and(|s| env["name"] != *s)
                || window
                    .operation
                    .as_ref()
                    .is_some_and(|s| attrs["ai.operation"] != *s)
                || window
                    .release
                    .as_ref()
                    .is_some_and(|s| env["resource"]["service_version"] != *s)
            {
                continue;
            }
            let pass = &attrs["pass"];
            let outcome = attrs["outcome"].as_str();
            if outcome == Some("error") {
                summary.errors += 1;
            } else if pass == true || pass == "true" {
                summary.passed += 1;
            } else if pass == false || pass == "false" {
                summary.failed += 1;
            } else {
                match outcome {
                    Some("pass") => summary.passed += 1,
                    Some("fail") => summary.failed += 1,
                    _ => summary.unscored += 1,
                }
            }
        }
        Ok(summary)
    }

    async fn operation_signals(
        &self,
        q: &EnvelopeQuery,
    ) -> anyhow::Result<Vec<crate::llm_operations::OperationSignal>> {
        let rows = self.rows.lock().await;
        Ok(rows
            .iter()
            .map(to_envelope_row)
            .filter_map(|row| {
                if q.tenant_id.as_ref().is_some_and(|t| t != &row.tenant_id)
                    || q.from_ms.is_some_and(|from| row.ingested_at_ms < from)
                    || q.to_ms.is_some_and(|to| row.ingested_at_ms >= to)
                    || row.kind != "span"
                {
                    return None;
                }
                let env: serde_json::Value = serde_json::from_str(&row.envelope).ok()?;
                crate::llm_operations::OperationSignal::from_envelope(
                    row.tenant_id,
                    row.signal_id,
                    &env,
                )
            })
            .collect())
    }

    async fn aggregate_envelopes(
        &self,
        q: &EnvelopeQuery,
        _group_by: GroupBy,
    ) -> anyhow::Result<Vec<GroupCount>> {
        *self.last_aggregate_query.lock().await = Some(q.clone());
        Ok(vec![])
    }

    async fn timeseries(
        &self,
        _tenant: &str,
        _from_ms: i64,
        _to_ms: i64,
        _event_name: Option<&str>,
        _bucket: TimeBucket,
    ) -> anyhow::Result<Vec<(i64, i64)>> {
        Ok(vec![])
    }

    async fn recent_bugs(&self, _tenant: &str) -> anyhow::Result<Vec<BugRow>> {
        Ok(vec![])
    }

    async fn breakdown(
        &self,
        _tenant: &str,
        _kind: &str,
        _dim: &str,
        _measure: BreakdownMeasure,
        _from_ms: i64,
        _to_ms: i64,
        _limit: i64,
    ) -> anyhow::Result<Vec<GroupCount>> {
        Ok(vec![])
    }

    async fn llm_cost(
        &self,
        _tenant: Option<&str>,
        _dim: LlmCostDim,
        _from_ms: i64,
        _to_ms: i64,
        _limit: i64,
    ) -> anyhow::Result<Vec<LlmCostRow>> {
        Ok(vec![])
    }

    async fn funnel(
        &self,
        _tenant: &str,
        _steps: &[String],
        _window_hours: i64,
        _from_ms: i64,
        _to_ms: i64,
    ) -> anyhow::Result<Vec<i64>> {
        Ok(vec![])
    }

    async fn retention(&self, _q: &RetentionQuery<'_>) -> anyhow::Result<Vec<RetentionCohort>> {
        Ok(vec![])
    }

    async fn stickiness(&self, _q: &StickinessQuery<'_>) -> anyhow::Result<StickinessResult> {
        Ok(StickinessResult {
            histogram: vec![],
            period_active: vec![],
        })
    }

    async fn dimensions(
        &self,
        _tenant: &str,
        _from_ms: i64,
        _to_ms: i64,
    ) -> anyhow::Result<DimensionsResult> {
        Ok(DimensionsResult {
            event_names: vec![],
            kinds: vec![],
            categories: vec![],
        })
    }

    async fn issues(
        &self,
        _tenant: &str,
        _from_ms: i64,
        _to_ms: i64,
        _limit: i64,
    ) -> anyhow::Result<Vec<IssueRow>> {
        Ok(vec![])
    }

    async fn file_evidence(
        &self,
        _tenant: &str,
        _service: &str,
        _from_ms: i64,
        _to_ms: i64,
    ) -> anyhow::Result<crate::file_evidence::EvidenceRows> {
        Ok(Default::default())
    }

    async fn upsert_release(
        &self,
        _tenant: &str,
        _release: &crate::file_evidence::Release,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn architecture(
        &self,
        _tenant: &str,
        _since_ms: i64,
        _from_ms: i64,
        _to_ms: i64,
    ) -> anyhow::Result<(
        Vec<crate::architecture::Snapshot>,
        Vec<crate::architecture::OutboundCalls>,
    )> {
        Ok(Default::default())
    }

    async fn upsert_issue_state(
        &self,
        _tenant: &str,
        _fingerprint: &str,
        _status: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn metrics_aggregate(&self, _q: &MetricsQuery<'_>) -> anyhow::Result<Vec<MetricsRow>> {
        Ok(vec![])
    }

    async fn list_alert_states(&self) -> anyhow::Result<Vec<AlertStateRow>> {
        Ok(vec![])
    }

    async fn upsert_alert_state(&self, _row: &AlertStateRow) -> anyhow::Result<()> {
        Ok(())
    }

    async fn get_notify_cursor(&self, _channel: &str) -> anyhow::Result<Option<i64>> {
        Ok(None)
    }

    async fn set_notify_cursor(&self, _channel: &str, _cursor_ms: i64) -> anyhow::Result<()> {
        Ok(())
    }

    async fn list_tenants(&self) -> anyhow::Result<Vec<TenantSummary>> {
        self.list_tenants_calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.list_tenants_delay).await;
        let rows = self.rows.lock().await;
        let mut by_tenant: std::collections::BTreeMap<&str, TenantSummary> = Default::default();
        for r in rows.iter() {
            let t = by_tenant
                .entry(&r.tenant_id)
                .or_insert_with(|| TenantSummary {
                    tenant_id: r.tenant_id.clone(),
                    count: 0,
                    first_seen_ms: r.ingested_at_ms,
                    last_seen_ms: r.ingested_at_ms,
                });
            t.count += 1;
            t.first_seen_ms = t.first_seen_ms.min(r.ingested_at_ms);
            t.last_seen_ms = t.last_seen_ms.max(r.ingested_at_ms);
        }
        Ok(by_tenant.into_values().collect())
    }

    async fn recent_rejections(&self, _limit: i64) -> anyhow::Result<Vec<RejectionRow>> {
        Ok(vec![])
    }

    async fn recent_scrub_events(&self, _limit: i64) -> anyhow::Result<Vec<ScrubEventSummaryRow>> {
        Ok(vec![])
    }
}
