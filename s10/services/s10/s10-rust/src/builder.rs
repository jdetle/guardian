//! EnvelopeBuilder — fluent API for constructing and sending envelopes.

use chrono::Utc;
use std::collections::HashMap;

use s10_schema::envelope::{BugInfo, SignalEnvelope, SignalKind, SpanInfo, SCHEMA_VERSION};
use s10_schema::ulid::Ulid;

use crate::client::S10Client;

pub struct EnvelopeBuilder {
    kind: SignalKind,
    name: Option<String>,
    attributes: HashMap<String, s10_schema::envelope::AttrValue>,
    measurements: HashMap<String, f64>,
    bug_info: Option<BugInfo>,
    span_info: Option<SpanInfo>,
}

impl EnvelopeBuilder {
    pub fn new(kind: SignalKind) -> Self {
        Self {
            kind,
            name: None,
            attributes: HashMap::new(),
            measurements: HashMap::new(),
            bug_info: None,
            span_info: None,
        }
    }

    /// Construct an `ai.usage` event for a single LLM call. Chain
    /// [`tokens`](Self::tokens) (and optionally [`measurement`](Self::measurement),
    /// e.g. a cost) to record usage.
    pub fn ai_usage(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self::new(SignalKind::Event)
            .name("ai.usage")
            .attr("ai.provider", serde_json::json!(provider.into()))
            .attr("ai.model", serde_json::json!(model.into()))
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn attr(mut self, key: &str, value: serde_json::Value) -> Self {
        let attr_val = match value {
            serde_json::Value::Bool(b) => s10_schema::envelope::AttrValue::Bool(b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    s10_schema::envelope::AttrValue::Int(i)
                } else {
                    s10_schema::envelope::AttrValue::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            serde_json::Value::String(s) => s10_schema::envelope::AttrValue::Str(s),
            v => s10_schema::envelope::AttrValue::Json(v),
        };
        self.attributes.insert(key.to_string(), attr_val);
        self
    }

    /// Record a single numeric measurement (web vitals, token counts, cost…).
    pub fn measurement(mut self, key: impl Into<String>, value: f64) -> Self {
        // NaN and infinity serialize as JSON `null`, and ingest then rejects
        // the whole envelope. Drop just the bad value instead.
        if value.is_finite() {
            self.measurements.insert(key.into(), value);
        }
        self
    }

    /// Record `input_tokens`, `output_tokens` and their `total_tokens` sum.
    /// Pairs with [`ai_usage`](Self::ai_usage).
    pub fn tokens(self, input: u64, output: u64) -> Self {
        self.measurement("input_tokens", input as f64)
            .measurement("output_tokens", output as f64)
            .measurement("total_tokens", (input + output) as f64)
    }

    pub fn bug_stack(mut self, stack: impl Into<String>) -> Self {
        let stack = stack.into();
        self.bug_info = Some(BugInfo {
            fingerprint: None,
            stack: Some(stack),
            frames: vec![],
            breadcrumbs: vec![],
            release: None,
        });
        self
    }

    pub fn span_times(mut self, start_time: i64, end_time: i64) -> Self {
        self.span_info = Some(SpanInfo {
            start_time,
            end_time,
            status: None,
            kind: None,
            events: vec![],
            links: vec![],
        });
        self
    }

    /// Set the span status (`ok` | `error` | `unset`). Call after
    /// [`span_times`](Self::span_times); a status without timings creates a
    /// zero-duration span rather than being dropped.
    pub fn span_status(mut self, status: s10_schema::envelope::SpanStatus) -> Self {
        let span = self.span_info.get_or_insert(SpanInfo {
            start_time: 0,
            end_time: 0,
            status: None,
            kind: None,
            events: vec![],
            links: vec![],
        });
        span.status = Some(status);
        self
    }

    pub fn build(self) -> SignalEnvelope {
        SignalEnvelope {
            schema_version: SCHEMA_VERSION.to_string(),
            signal_id: Ulid::generate(),
            occurred_at: Utc::now(),
            kind: self.kind,
            ingested_at: None,
            tenant_id: None,
            source: "own".to_string(),
            source_event_id: None,
            received_via: "sdk".to_string(),
            consent: None,
            resource: None,
            identity: None,
            context: None,
            trace_context: None,
            name: self.name,
            severity: None,
            category: None,
            body: None,
            attributes: self.attributes,
            measurements: self.measurements,
            metric: None,
            span: self.span_info,
            log: None,
            bug: self.bug_info,
        }
    }

    /// Build and send the envelope. Fire-and-forget.
    pub async fn send(self, client: &S10Client) {
        let envelope = self.build();
        client.send_envelope(&envelope).await;
    }
}
