//! `SignalEnvelope`: the s10 v2 wire format.
//!
//! One struct covers every signal kind; the `kind` field says which one it is.
//! Only `kind`, `signal_id` and `occurred_at` are required. Everything else is
//! optional, so senders can include just what they have.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::ulid::Ulid;

/// Schema version string sent in every envelope.
pub const SCHEMA_VERSION: &str = "s10/2";

// ── SignalKind ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignalKind {
    Event,
    Identify,
    Alias,
    Group,
    Page,
    Log,
    Metric,
    Span,
    Bug,
    Eval,
    Raw,
}

// ── Attribute values (OTel-compatible) ───────────────────────────────────────

/// Typed attribute value. String representation of OTel `AnyValue`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AttrValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// Arrays and nested KV-lists stored as JSON for forward compat.
    Json(serde_json::Value),
}

// ── Sub-objects ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Resource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignalIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anonymous_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignalContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pathname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referrer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utm_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utm_medium: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utm_campaign: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utm_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utm_term: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_height: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraceContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_flags: Option<u8>,
}

// ── Consent ──────────────────────────────────────────────────────────────────

/// Consent for each purpose. Checked in the adapter, before the WAL write.
/// Our own traffic (`source = "own"`) defaults every purpose to `true`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Consent {
    #[serde(default = "default_true")]
    pub analytics: bool,
    #[serde(default = "default_true")]
    pub marketing: bool,
    #[serde(default = "default_true")]
    pub performance: bool,
    #[serde(default = "default_true")]
    pub functional: bool,
}

impl Default for Consent {
    fn default() -> Self {
        Self {
            analytics: true,
            marketing: true,
            performance: true,
            functional: true,
        }
    }
}

fn default_true() -> bool {
    true
}

// ── Kind-specific sub-objects (ingest stores these as-is) ────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricInfo {
    #[serde(rename = "type")]
    pub metric_type: MetricKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_points: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricKind {
    Gauge,
    Counter,
    Histogram,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpanKind {
    Internal,
    Server,
    Client,
    Producer,
    Consumer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpanStatus {
    Unset,
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpanInfo {
    pub start_time: i64,
    pub end_time: i64,
    #[serde(default)]
    pub status: Option<SpanStatus>,
    #[serde(default)]
    pub kind: Option<SpanKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_body: Option<serde_json::Value>,
}

/// One step of a stack. Every field may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackFrame {
    /// As the runtime gave it. It can be a repository path, an absolute path or
    /// the address of a bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// `false` for library code. Missing when the client did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_app: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BugInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    /// The same stack, one entry per step, crash site first. Readers fall back
    /// to `stack` when this is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<StackFrame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breadcrumbs: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
}

// ── SignalEnvelope ────────────────────────────────────────────────────────────

/// The s10 v2 wire envelope.
///
/// Required fields: `kind`, `signal_id` (ULID), `occurred_at` (RFC3339).
/// Everything else is optional. The server always sets `tenant_id` itself and
/// overwrites whatever the client sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalEnvelope {
    /// Always "s10/2". Ingest overwrites whatever the client sent.
    #[serde(default = "default_schema_version")]
    pub schema_version: String,

    /// ULID picked by the client. Used to drop duplicates, so it must be
    /// unique within a tenant.
    pub signal_id: Ulid,

    /// Client wall-clock time of the signal. RFC3339.
    pub occurred_at: DateTime<Utc>,

    /// Signal kind. Decides how the signal is processed.
    pub kind: SignalKind,

    /// Server-assigned ingest timestamp. Ignored if client provides it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ingested_at: Option<DateTime<Utc>>,

    /// Server-injected tenant. Never trusted from client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,

    // ── Source attribution ───────────────────────────────────────────────────
    /// Origin of the signal: `"own"` for first-party SDK traffic, or a vendor
    /// name (`"posthog"`, `"ga4"`, `"plausible"`, …) for forwarded signals.
    #[serde(default = "default_source")]
    pub source: String,

    /// The vendor's own event id. Together with `source` it's the dedup key,
    /// so the same event arriving twice (say, once live and once in a batch
    /// export, or again on WAL replay) is only stored once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<String>,

    /// Transport that delivered this signal:
    /// `"sdk" | "webhook" | "blob_export" | "pull" | "tee_client" | "tee_server"`.
    #[serde(default = "default_received_via")]
    pub received_via: String,

    /// Consent for each purpose. Checked in the adapter, before the WAL write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<Consent>,

    // ── Emitter ──────────────────────────────────────────────────────────────
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<Resource>,

    // ── Subject ──────────────────────────────────────────────────────────────
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<SignalIdentity>,

    // ── Request context ──────────────────────────────────────────────────────
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<SignalContext>,

    // ── Distributed tracing ──────────────────────────────────────────────────
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_context: Option<TraceContext>,

    // ── Common payload fields ────────────────────────────────────────────────
    /// Event name / metric name / span operation / log message title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// Optional category for grouping related signals (e.g. "auth", "checkout").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,

    /// Log / bug severity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,

    /// Kind-dependent body (string, JSON object, or raw bytes as base64).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,

    /// Typed key-value attributes (OTel-compatible).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub attributes: HashMap<String, AttrValue>,

    /// Numeric measurements (web vitals, custom counters).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub measurements: HashMap<String, f64>,

    // ── Kind-specific sub-objects (stored as-is) ─────────────────────────────
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric: Option<MetricInfo>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<SpanInfo>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<LogInfo>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub bug: Option<BugInfo>,
}

fn default_schema_version() -> String {
    SCHEMA_VERSION.to_string()
}

fn default_source() -> String {
    "own".to_string()
}

fn default_received_via() -> String {
    "sdk".to_string()
}

impl SignalEnvelope {
    /// Inject the server-side fields that must not come from the client.
    pub fn inject_server_fields(&mut self, tenant_id: &str) {
        self.tenant_id = Some(tenant_id.to_string());
        self.ingested_at = Some(Utc::now());
        self.schema_version = SCHEMA_VERSION.to_string();
        // If the sender didn't set a category, pick a default from `kind` so
        // breakdowns have something to group on. A category the sender set is
        // always kept.
        if self.category.is_none() {
            self.category = Some(default_category_for(self.kind).to_string());
        }
    }

    /// Basic validation. There are no per-kind checks yet: we accept any
    /// well-formed envelope.
    pub fn validate_required(&self) -> Result<(), &'static str> {
        // The required fields are already checked during parsing:
        // signal_id by the Ulid type, occurred_at by DateTime<Utc>, and kind
        // by the enum.
        Ok(())
    }
}

/// Default `category` for an envelope whose sender didn't set one. Uses the
/// same labels as the console (`CATEGORY` in `lib/enums.ts`): performance,
/// navigation, lifecycle, error, product, auth, system. When in doubt we pick
/// `product`, so business events end up somewhere useful instead of `system`.
pub fn default_category_for(kind: SignalKind) -> &'static str {
    match kind {
        SignalKind::Bug => "error",
        SignalKind::Page => "navigation",
        SignalKind::Metric => "performance",
        SignalKind::Span => "performance",
        SignalKind::Log => "system",
        SignalKind::Raw => "system",
        // Eval results are about quality, so group them with the product
        // events they score.
        SignalKind::Eval => "product",
        SignalKind::Event | SignalKind::Identify | SignalKind::Alias | SignalKind::Group => {
            "product"
        }
    }
}

#[cfg(test)]
mod category_fallback_tests {
    use super::*;

    fn env(kind: &str, with_category: Option<&str>) -> SignalEnvelope {
        let cat_field = match with_category {
            Some(c) => format!(r#","category":"{c}""#),
            None => String::new(),
        };
        let json = format!(
            r#"{{"signal_id":"01J0000000000000000000000A","occurred_at":"2026-06-01T00:00:00Z","kind":"{kind}"{cat_field}}}"#
        );
        serde_json::from_str(&json).expect("envelope fixture parses")
    }

    #[test]
    fn each_kind_gets_a_default_category() {
        // Every SignalKind must have a non-empty default.
        for kind in [
            SignalKind::Event,
            SignalKind::Identify,
            SignalKind::Alias,
            SignalKind::Group,
            SignalKind::Page,
            SignalKind::Log,
            SignalKind::Metric,
            SignalKind::Span,
            SignalKind::Bug,
            SignalKind::Eval,
            SignalKind::Raw,
        ] {
            let cat = default_category_for(kind);
            assert!(
                !cat.is_empty(),
                "kind {:?} has empty default category",
                kind
            );
        }
    }

    #[test]
    fn eval_defaults_to_product() {
        assert_eq!(default_category_for(SignalKind::Eval), "product");
        let e = env("eval", None);
        assert_eq!(e.kind, SignalKind::Eval);
    }

    #[test]
    fn inject_fills_category_when_missing() {
        let mut e = env("bug", None);
        e.inject_server_fields("rust-blog");
        assert_eq!(e.category.as_deref(), Some("error"));
    }

    #[test]
    fn inject_does_not_overwrite_sender_provided_category() {
        let mut e = env("bug", Some("auth"));
        e.inject_server_fields("rust-blog");
        // Sender said auth (e.g. an auth-flow bug). We do not relabel it.
        assert_eq!(e.category.as_deref(), Some("auth"));
    }

    #[test]
    fn page_defaults_to_navigation() {
        let mut e = env("page", None);
        e.inject_server_fields("rust-blog");
        assert_eq!(e.category.as_deref(), Some("navigation"));
    }

    #[test]
    fn event_defaults_to_product() {
        let mut e = env("event", None);
        e.inject_server_fields("rust-blog");
        assert_eq!(e.category.as_deref(), Some("product"));
    }
}
