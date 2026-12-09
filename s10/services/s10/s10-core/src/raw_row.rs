//! A row in the Postgres `raw_envelopes` table. Every signal kind lives in
//! this one table, stored as JSON.

use s10_schema::envelope::SignalEnvelope;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawEnvelopeRow {
    pub tenant_id: String,
    /// Milliseconds since epoch (epoch ms)
    pub ingested_at_ms: i64,
    pub signal_id: String,
    pub kind: String,
    /// Full envelope JSON
    pub envelope: String,
    /// Where the signal came from: `"own"` or a vendor name.
    pub source: String,
    /// Vendor-native event id; `(source, source_event_id)` is the dedup key. Empty when absent.
    pub source_event_id: String,
    /// Transport that delivered the signal.
    pub received_via: String,
}

impl RawEnvelopeRow {
    /// Build a row from an ingested envelope. The source fields get copied
    /// into their own Postgres columns.
    pub fn from_envelope(tenant_id: &str, env: &SignalEnvelope, envelope_json: String) -> Self {
        Self {
            tenant_id: tenant_id.to_string(),
            ingested_at_ms: chrono::Utc::now().timestamp_millis(),
            signal_id: env.signal_id.to_string(),
            kind: format!("{:?}", env.kind).to_lowercase(),
            envelope: envelope_json,
            source: env.source.clone(),
            source_event_id: env.source_event_id.clone().unwrap_or_default(),
            received_via: env.received_via.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawEnvelopeRejectionRow {
    pub tenant_id: String,
    pub kind: String,
    pub name: String,
    pub reason: String,
    pub signal_id: String,
    pub distinct_combos: u64,
    pub attribute_keys_sorted: String,
    /// Milliseconds since epoch (epoch ms)
    pub rejected_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrubEventRow {
    pub tenant_id: String,
    /// Milliseconds since epoch (epoch ms)
    pub occurred_at_ms: i64,
    pub signal_id: String,
    pub kind: String,
    pub rule_label: String,
    pub hits: u32,
}
