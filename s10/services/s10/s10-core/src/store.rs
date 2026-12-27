//! The storage trait. Ingest and query talk to this, not to Postgres directly,
//! so tests can swap in an in-memory store.

use async_trait::async_trait;

use crate::raw_row::{RawEnvelopeRejectionRow, RawEnvelopeRow, ScrubEventRow};

#[derive(Default, Debug, PartialEq, serde::Serialize)]
pub struct EvalSummary {
    pub passed: i64,
    pub failed: i64,
    pub unscored: i64,
    pub errors: i64,
}

pub struct EvalWindow {
    pub tenant: Option<String>,
    pub from_ms: i64,
    pub to_ms: i64,
    pub suite: Option<String>,
    pub operation: Option<String>,
    pub release: Option<String>,
}

// async_trait marks its generated futures #[must_use]; newer clippy flags
// that as doubled up. Nothing to fix on our side.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait RawStore: Send + Sync {
    async fn eval_summary(
        &self,
        window: &crate::store::EvalWindow,
    ) -> anyhow::Result<crate::store::EvalSummary>;
    async fn ping(&self) -> anyhow::Result<()>;
    async fn insert_raw(&self, row: &RawEnvelopeRow) -> anyhow::Result<()>;
    async fn insert_rejection(&self, row: &RawEnvelopeRejectionRow) -> anyhow::Result<()>;
    async fn insert_scrub_events(&self, rows: &[ScrubEventRow]) -> anyhow::Result<()>;
    /// Count of `event` signals per time bucket, as `(bucket_start_ms, count)`.
    async fn timeseries(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
        event_name: Option<&str>,
        bucket: TimeBucket,
    ) -> anyhow::Result<Vec<(i64, i64)>>;
    async fn recent_bugs(&self, tenant: &str) -> anyhow::Result<Vec<BugRow>>;

    /// Fetch a single envelope by signal_id, optionally scoped to a tenant.
    async fn get_envelope(
        &self,
        tenant_id: Option<&str>,
        signal_id: &str,
    ) -> anyhow::Result<Option<serde_json::Value>>;
    /// Cross-tenant flexible search over `raw_envelopes`. Powers the admin API.
    async fn query_envelopes(&self, q: &EnvelopeQuery) -> anyhow::Result<Vec<EnvelopeRow>>;
    /// Cross-tenant grouped counts over `raw_envelopes`. Powers the admin API.
    async fn aggregate_envelopes(
        &self,
        q: &EnvelopeQuery,
        group_by: GroupBy,
    ) -> anyhow::Result<Vec<GroupCount>>;
    /// Tenant-scoped top-N breakdown of a single dimension. `dim` is validated
    /// by the store against an allowlist; identity dimensions are rejected so
    /// per-identity values are never grouped on.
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
    ) -> anyhow::Result<Vec<GroupCount>>;
    /// LLM cost rollup over `ai.usage` events and `ai.generation` spans.
    /// Groups by model, provider, both, operation or calendar day, and sums
    /// `cost_usd`, tokens and call count. Category groupings are sorted by
    /// spend, highest first. `Day` is sorted by date. Rows with no recorded
    /// `cost_usd` are priced from `pricing.yaml`; a recorded cost always wins.
    /// A malformed value counts as 0 but still counts as a call, so one bad row
    /// can't break the query. `tenant = None` rolls up every tenant (operators
    /// only); `Some` pins one tenant.
    async fn llm_cost(
        &self,
        tenant: Option<&str>,
        dim: LlmCostDim,
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<LlmCostRow>>;
    /// Operation and generation spans ingested in the selected window.
    async fn operation_signals(
        &self,
        q: &EnvelopeQuery,
    ) -> anyhow::Result<Vec<crate::llm_operations::OperationSignal>>;
    /// Tenant-scoped funnel: count of distinct identities reaching each ordered
    /// step within `window_hours` of step 1. `steps` must be 2–8 names; the
    /// store binds them as parameters. Events missing both identity IDs
    /// are excluded. Returns one count per step, in order.
    async fn funnel(
        &self,
        tenant: &str,
        steps: &[String],
        window_hours: i64,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<Vec<i64>>;
    async fn site_report(
        &self,
        _tenant: &str,
        _from: i64,
        _to: i64,
        _goal: &str,
        _step: i64,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("site reports require Postgres")
    }

    /// Tenant-scoped cohort retention. Identities are bucketed by the period
    /// (`day`|`week`) of their first `cohort_event`; `sizes[i]` counts how many
    /// returned in period `i` (period 0 = cohort size). `return_event = None`
    /// counts any reportable event as a return. Events missing both identity IDs are
    /// excluded. `periods` is the number of period columns to emit.
    async fn retention(&self, q: &RetentionQuery<'_>) -> anyhow::Result<Vec<RetentionCohort>>;
    /// Tenant-scoped stickiness: how habitual the active base is within the
    /// window. Buckets each identity by the count of distinct active periods
    /// (`day`|`week`) it had (the `histogram`), and returns the active-unique
    /// count per period (the DAU/WAU series). `event = None` counts any reportable event as
    /// activity. Events missing both identity IDs are excluded. The handler
    /// derives the stickiness ratio and totals from the histogram.
    async fn stickiness(&self, q: &StickinessQuery<'_>) -> anyhow::Result<StickinessResult>;
    /// Tenant-scoped discovery for the console autocomplete: distinct event
    /// `name`s (capped, most-recent-active first) plus distinct `kind` and
    /// `category` values seen for the tenant in `[from_ms, to_ms)`. Powers the
    /// Ask-panel suggestions; never returns per-identity values.
    async fn dimensions(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<DimensionsResult>;
    /// Sentry-style issue list: bug envelopes grouped by fingerprint
    /// (`bug.fingerprint`, falling back to `attributes.fingerprint`, then the
    /// envelope name), with counts, first/last seen, affected users, the
    /// newest sample signal id, and the human verdict from `issue_states`
    /// (default `open`). Ordered by last-seen descending.
    async fn issues(
        &self,
        tenant: &str,
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<IssueRow>>;
    /// The newest architecture snapshot of each provider since `since_ms`, and
    /// the calls our own services made in `[from_ms, to_ms)`.
    async fn architecture(
        &self,
        tenant: &str,
        since_ms: i64,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<(
        Vec<crate::architecture::Snapshot>,
        Vec<crate::architecture::OutboundCalls>,
    )> {
        let _ = (tenant, since_ms, from_ms, to_ms);
        anyhow::bail!("architecture requires Postgres")
    }
    /// Errors of one service in `[from_ms, to_ms)`, grouped by fingerprint,
    /// release and stack, with what is needed to join them to files.
    async fn file_evidence(
        &self,
        tenant: &str,
        service: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<crate::file_evidence::EvidenceRows> {
        let _ = (tenant, service, from_ms, to_ms);
        anyhow::bail!("file evidence requires Postgres")
    }
    /// Record which commit a version was built from. The same version again
    /// replaces the row, so a deploy can run twice.
    async fn upsert_release(
        &self,
        tenant: &str,
        release: &crate::file_evidence::Release,
    ) -> anyhow::Result<()> {
        let _ = (tenant, release);
        anyhow::bail!("releases require Postgres")
    }
    async fn tenant_daily_volume(
        &self,
        _from_ms: i64,
        _to_ms: i64,
    ) -> anyhow::Result<Vec<(String, i64, i64)>> {
        anyhow::bail!("grouped tenant volume is unsupported by this store")
    }
    async fn production_issues(
        &self,
        tenants: &[String],
        from_ms: i64,
        to_ms: i64,
        limit: i64,
    ) -> anyhow::Result<Vec<(String, IssueRow, String)>> {
        let _ = (tenants, from_ms, to_ms, limit);
        anyhow::bail!("production issue queries are unsupported by this store")
    }
    /// Set the human verdict for one issue group. Upserts
    /// `(tenant, fingerprint) → status` with `updated_at = now()`.
    async fn upsert_issue_state(
        &self,
        tenant: &str,
        fingerprint: &str,
        status: &str,
    ) -> anyhow::Result<()>;
    /// Number crunching over matching envelopes: count, error count, avg, sum
    /// and p50/p95/p99 of the chosen value, grouped by an attribute or a time
    /// bucket. Used for the APM views (`http.server.request` latency by route
    /// or over time) and uptime availability. Only aggregates come back, never
    /// envelope text. The store checks value/group keys, and every SQL
    /// fragment comes from an enum.
    async fn metrics_aggregate(&self, q: &MetricsQuery<'_>) -> anyhow::Result<Vec<MetricsRow>>;
    /// All alert rule states, newest change first. Used by /v1/alerts and by
    /// the sentinel to look up the previous state. Rule details are copied
    /// into the row when it's evaluated, so readers don't need rules.yaml.
    async fn list_alert_states(&self) -> anyhow::Result<Vec<AlertStateRow>>;
    /// Persist one rule's state after an evaluation cycle.
    async fn upsert_alert_state(&self, row: &AlertStateRow) -> anyhow::Result<()>;
    /// Where a sentinel notification channel left off: the ingest time (epoch
    /// ms) it has already notified up to. `None` before the first run.
    async fn get_notify_cursor(&self, channel: &str) -> anyhow::Result<Option<i64>>;
    /// Advance a notification channel's cursor after a successful send.
    async fn set_notify_cursor(&self, channel: &str, cursor_ms: i64) -> anyhow::Result<()>;
    /// Per-tenant signal counts and first/last-seen timestamps.
    async fn list_tenants(&self) -> anyhow::Result<Vec<TenantSummary>>;
    /// Most recent envelope rejections across all tenants. Powers the admin ops view.
    async fn recent_rejections(&self, limit: i64) -> anyhow::Result<Vec<RejectionRow>>;
    /// Most recent PII-scrub events across all tenants. Powers the admin ops view.
    async fn recent_scrub_events(&self, limit: i64) -> anyhow::Result<Vec<ScrubEventSummaryRow>>;
}

pub struct BugRow {
    pub signal_id: String,
    pub ingested_at_ms: i64,
    pub envelope: String,
}

/// Hard ceiling on rows returned by a single admin query.
pub const MAX_QUERY_LIMIT: i64 = 1000;

/// Sort direction for [`EnvelopeQuery`] results, by `ingested_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Newest,
    Oldest,
}

/// Dimension to group an aggregate query on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Tenant,
    Kind,
    Name,
    Hour,
    Day,
    Category,
}

/// Infrastructure events are still available to explicit diagnostic queries.
/// Exact matches prevent accidental removal of product events with similar names.
pub const AUTOMATIC_EVENTS: &[&str] = &[
    "$pageleave",
    "pageleave",
    "page_leave",
    "page.leave",
    "posthog.$pageleave",
    "$autocapture",
    "posthog.$autocapture",
    "$identify",
    "$set",
    "$groupidentify",
    "$feature_flag_called",
    "posthog.$feature_flag_called",
    "$web_vitals",
    "web_vitals",
    "flag.evaluated",
    "uptime.check",
    "synthetic.public_navigation",
    "synthetic.delivery_check",
    "synthetic.monitor.setup",
    "claude.auth.refreshed",
    "service.start",
    "app.started",
    "server.started",
    "server.stopping",
    "server.sleeping",
    "server.hand_off",
];

/// A flexible cross-tenant query over `raw_envelopes`. Every field is optional;
/// an empty query returns the most recent envelopes across all tenants.
#[derive(Debug, Clone, Default)]
pub struct EnvelopeQuery {
    pub tenant_id: Option<String>,
    /// Tenants to leave out of the result. Used to hide our own telemetry (e.g.
    /// the `s10-console` tenant) from cross-tenant reports. Empty by default.
    pub tenant_exclusions: Vec<String>,
    /// Omit automatic events before sorting, counting or limiting.
    pub report_only: bool,
    pub kind: Option<String>,
    pub name: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// `(json_path, value)` equality filters. `json_path` is whitelisted by the
    /// store: `name`, `severity`, `identity.distinct_id`, `attributes.<key>`.
    pub attribute_filters: Vec<(String, String)>,
    pub limit: i64,
    pub offset: i64,
    pub order: SortOrder,
}

pub struct EnvelopeRow {
    pub tenant_id: String,
    pub signal_id: String,
    pub kind: String,
    pub ingested_at_ms: i64,
    pub envelope: String,
}

pub struct GroupCount {
    pub key: String,
    pub count: i64,
}

/// What a breakdown counts per key. `Events` is `count(*)`. `Uniques` is an
/// exact distinct count with an anonymous ID fallback, which Postgres handles fine
/// at our scale. Because it's an enum, no caller text reaches SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreakdownMeasure {
    #[default]
    Events,
    Uniques,
}

/// What to group an LLM cost rollup by. Each variant maps to a fixed SQL
/// expression in the store, so caller text never reaches SQL. `Day` groups by
/// calendar day (`YYYY-MM-DD` keys, in date order) for spend-over-time charts.
/// The others are categories, sorted by spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmCostDim {
    Model,
    Provider,
    ModelProvider,
    Operation,
    Day,
}

/// One row of an LLM cost rollup: a model/provider key with its call count,
/// token totals, and summed USD cost over the window.
pub struct LlmCostRow {
    pub key: String,
    pub calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
}

/// One cohort row of a retention matrix. `cohort` labels the cohort period;
/// `sizes[i]` is the count of identities active in period `i` (index 0 = the
/// cohort's own size).
pub struct RetentionCohort {
    pub cohort: String,
    pub sizes: Vec<i64>,
}

/// One alert rule's saved state. `status` is `ok` or `firing`. `since_ms` is
/// when it last changed. The rule's details are copied in alongside.
#[derive(Debug, Clone)]
pub struct AlertStateRow {
    pub rule_id: String,
    pub tenant_id: String,
    pub status: String,
    pub since_ms: i64,
    pub last_value: f64,
    pub last_eval_ms: i64,
    pub last_notified_ms: Option<i64>,
    pub title: String,
    pub severity: String,
    pub runbook_url: String,
    pub threshold: f64,
    pub comparison: String,
}

/// One grouped issue: a fingerprint with its occurrence stats and verdict.
pub struct IssueRow {
    pub fingerprint: String,
    /// Newest envelope name in the group — the human-readable title.
    pub title: String,
    pub count: i64,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    /// Exact distinct count of `identity.distinct_id` (empty ids excluded).
    pub affected_users: i64,
    /// Newest sample envelope for drill-in.
    pub latest_signal_id: String,
    pub severity: String,
    /// `open` | `resolved` | `ignored` (open when no verdict stored).
    pub status: String,
    /// When the verdict was last set; 0 when no verdict stored.
    pub status_updated_ms: i64,
}

/// What numeric value a metrics aggregation reads per matching envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsValue {
    /// `span.end_time - span.start_time` in epoch ms. This is how
    /// `http.server.request` durations are measured. Rows without span times
    /// are skipped.
    SpanDurationMs,
    /// A named `measurements.<key>` field. The store validates the key
    /// (ascii alnum/`_`/`.`) before it reaches SQL.
    Measurement(String),
}

/// Granularity for time-bucketed metrics groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeBucket {
    Minute,
    Hour,
    Day,
}

/// How to group a metrics aggregation. Attribute keys are checked the same way
/// as measurement keys. Context keys come from a fixed list in the handler
/// (pathname, route and so on, never ip or user_agent, which identify people).
/// Buckets use epoch-ms strings as keys so the console can plot them directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsGroup {
    Attribute(String),
    /// A key under the envelope's `context` object (e.g. `pathname` for
    /// web-vitals-by-page).
    Context(String),
    Bucket(TimeBucket),
}

/// A tenant-scoped numeric aggregation request.
pub struct MetricsQuery<'a> {
    pub tenant: &'a str,
    /// Envelope kind to scan (usually `span`).
    pub kind: &'a str,
    /// Envelope name to scan (e.g. `http.server.request`, `uptime.check`).
    pub name: &'a str,
    pub value: MetricsValue,
    pub group: MetricsGroup,
    pub from_ms: i64,
    pub to_ms: i64,
    pub limit: i64,
}

/// One group of a metrics aggregation. `error_count` counts rows whose
/// `span.status` is `error` (0 for non-span populations).
pub struct MetricsRow {
    pub key: String,
    pub count: i64,
    pub error_count: i64,
    pub avg: f64,
    pub sum: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
}

/// Parameters for [`RawStore::retention`]. `return_event = None` counts any
/// event as a return; `granularity` is `day` or `week` (validated by the store).
pub struct RetentionQuery<'a> {
    pub tenant: &'a str,
    pub cohort_event: &'a str,
    pub return_event: Option<&'a str>,
    pub granularity: &'a str,
    pub periods: i64,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Parameters for [`RawStore::stickiness`]. `event = None` counts any reportable event as
/// activity; `granularity` is `day` or `week` (validated by the store).
pub struct StickinessQuery<'a> {
    pub tenant: &'a str,
    pub event: Option<&'a str>,
    pub granularity: &'a str,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Result of [`RawStore::stickiness`]. `histogram` is `(active_periods,
/// user_count)` rows — how many identities were active in exactly N distinct
/// periods — ascending by `active_periods`. `period_active` is `(period_start_ms,
/// active_user_count)` rows ascending by period: the DAU/WAU series.
pub struct StickinessResult {
    pub histogram: Vec<(i64, i64)>,
    pub period_active: Vec<(i64, i64)>,
}

/// Discovery payload for [`RawStore::dimensions`]. `event_names` are ordered
/// most-recently-active first and capped by the store; `kinds`/`categories` are
/// the distinct values seen for the tenant in the window.
pub struct DimensionsResult {
    pub event_names: Vec<String>,
    pub kinds: Vec<String>,
    pub categories: Vec<String>,
}

/// Width of the trailing window behind [`TenantSummary::count`].
pub const TENANT_COUNT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// One row of `/v1/admin/tenants`.
#[derive(Clone, Debug)]
pub struct TenantSummary {
    pub tenant_id: String,
    /// Signals ingested in the last [`TENANT_COUNT_WINDOW_MS`]. This is not an
    /// all-time total. An exact all-time count needs a full heap scan per
    /// tenant, and planner estimates can be weeks stale (a new tenant doesn't
    /// show up in them at all). So we report what an index range scan can
    /// answer cheaply.
    pub count: i64,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
}

/// A rejected envelope, as recorded in `raw_envelopes_rejections`.
pub struct RejectionRow {
    pub tenant_id: String,
    pub kind: String,
    pub name: String,
    pub reason: String,
    pub signal_id: String,
    pub distinct_combos: i64,
    pub attribute_keys: String,
    pub rejected_at_ms: i64,
}

/// A PII-scrub event, as recorded in `raw_envelopes_scrub_events`.
pub struct ScrubEventSummaryRow {
    pub tenant_id: String,
    pub kind: String,
    pub signal_id: String,
    pub rule_label: String,
    pub hits: i64,
    pub occurred_at_ms: i64,
}
