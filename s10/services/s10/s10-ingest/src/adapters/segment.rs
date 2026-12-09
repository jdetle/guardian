//! Segment webhook adapter (track/identify/page/group).
//!
//! Checks the X-Signature header (HMAC-SHA256, hex; see
//! https://segment.com/docs/connections/destinations/catalog/webhooks/#authentication).
//! The shared secret is in `SEGMENT_WEBHOOK_SECRET`. If it isn't set, every
//! request is accepted (for local dev). If it is set, a request with a
//! missing or wrong signature produces no envelopes.

use bytes::Bytes;
use chrono::Utc;
use hmac::{Hmac, Mac};
use s10_schema::envelope::{AttrValue, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;
use sha2::Sha256;
use std::collections::HashMap;

/// Verify Segment X-Signature header (HMAC-SHA256, hex).
///
/// Older Segment webhook destinations signed with SHA1. Newer ones use
/// SHA256, and that's all we support. To move an old webhook over, switch it
/// to SHA256 on the Segment side.
pub fn verify_signature(body: &[u8], sig_header: Option<&str>) -> Result<(), &'static str> {
    let secret = std::env::var("SEGMENT_WEBHOOK_SECRET").unwrap_or_default();
    if secret.is_empty() {
        return Ok(());
    }
    let provided = sig_header.ok_or("missing X-Signature header")?;

    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| "hmac init failed")?;
    mac.update(body);
    let expected = hex::encode(mac.finalize().into_bytes());

    if expected.len() != provided.len() {
        return Err("Segment signature length mismatch");
    }
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(provided.bytes()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err("Segment signature mismatch");
    }
    Ok(())
}

pub fn parse(body: &Bytes, sig: Option<&str>, _tenant_id: &str) -> Vec<SignalEnvelope> {
    if let Err(e) = verify_signature(body, sig) {
        tracing::warn!(error=%e, "Segment signature verification failed");
        return vec![];
    }
    let event: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    let msg_type = event["type"].as_str().unwrap_or("track").to_string();

    let kind = match msg_type.as_str() {
        "identify" => SignalKind::Identify,
        "page" => SignalKind::Page,
        "group" => SignalKind::Group,
        "alias" => SignalKind::Alias,
        _ => SignalKind::Event,
    };

    let occurred_at = event["timestamp"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);

    let distinct_id = event["userId"]
        .as_str()
        .or_else(|| event["anonymousId"].as_str())
        .map(String::from);

    let anonymous_id = event["anonymousId"].as_str().map(String::from);

    let mut attributes = HashMap::new();
    if let Some(props) = event["properties"].as_object() {
        for (k, v) in props {
            if let Some(s) = v.as_str() {
                attributes.insert(format!("segment.{}", k), AttrValue::Str(s.to_string()));
            }
        }
    }
    attributes.insert(
        "segment.source".to_string(),
        AttrValue::Str(
            event["context"]["library"]["name"]
                .as_str()
                .unwrap_or("segment")
                .to_string(),
        ),
    );

    let env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind,
        ingested_at: None,
        tenant_id: None,
        source: "segment".to_string(),
        source_event_id: event["messageId"].as_str().map(String::from),
        received_via: "webhook".to_string(),
        consent: None,
        resource: None,
        identity: Some(SignalIdentity {
            distinct_id,
            anonymous_id,
            session_id: None,
            project_id: None,
        }),
        context: None,
        trace_context: None,
        name: event["event"]
            .as_str()
            .or_else(|| event["name"].as_str())
            .map(String::from),
        category: None,
        severity: None,
        body: None,
        attributes,
        measurements: HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug: None,
    };

    vec![env]
}

/// Registry entry for [`crate::adapters::webhook_registry`].
pub struct SegmentAdapter;

impl crate::adapters::WebhookAdapter for SegmentAdapter {
    fn source(&self) -> &'static str {
        "segment"
    }
    fn parse(&self, body: &Bytes, sig: Option<&str>, tenant_id: &str) -> Vec<SignalEnvelope> {
        parse(body, sig, tenant_id)
    }
}
