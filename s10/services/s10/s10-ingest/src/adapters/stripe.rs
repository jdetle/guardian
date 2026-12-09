//! Stripe webhook adapter.
//! Verifies Stripe-Signature HMAC-SHA256 + timestamp tolerance.
//! Maps common Stripe event types to SignalEnvelopes.

use bytes::Bytes;
use chrono::Utc;
use hmac::{Hmac, Mac};
use s10_schema::envelope::{AttrValue, SignalEnvelope, SignalIdentity, SignalKind};
use s10_schema::ulid::Ulid;
use sha2::Sha256;
use std::collections::HashMap;

/// Verify Stripe webhook signature. Returns Ok if valid or if no secret configured.
pub fn verify_signature(body: &[u8], sig_header: Option<&str>) -> Result<(), &'static str> {
    let secret = std::env::var("STRIPE_WEBHOOK_SECRET").unwrap_or_default();
    if secret.is_empty() {
        return Ok(()); // not configured — permissive for dev
    }
    let sig_header = sig_header.ok_or("missing Stripe-Signature header")?;

    // Parse: t=<timestamp>,v1=<hmac>,...
    let mut timestamp = None;
    let mut v1_sig = None;
    for part in sig_header.split(',') {
        if let Some(ts) = part.strip_prefix("t=") {
            timestamp = Some(ts.to_string());
        }
        if let Some(sig) = part.strip_prefix("v1=") {
            v1_sig = Some(sig.to_string());
        }
    }

    let timestamp = timestamp.ok_or("no timestamp in Stripe-Signature")?;
    let v1_sig = v1_sig.ok_or("no v1 sig in Stripe-Signature")?;

    // Check timestamp tolerance: reject if > 300s old
    let ts: i64 = timestamp.parse().map_err(|_| "invalid timestamp")?;
    let now = Utc::now().timestamp();
    if (now - ts).abs() > 300 {
        return Err("Stripe webhook timestamp too old (replay attack?)");
    }

    let payload = format!("{}.{}", timestamp, String::from_utf8_lossy(body));
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| "hmac init failed")?;
    mac.update(payload.as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());

    if expected != v1_sig {
        return Err("Stripe signature mismatch");
    }
    Ok(())
}

pub fn parse(body: &Bytes, sig: Option<&str>, _tenant_id: &str) -> Vec<SignalEnvelope> {
    if let Err(e) = verify_signature(body, sig) {
        tracing::warn!(error=%e, "Stripe signature verification failed");
        return vec![];
    }

    let event: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    let event_type = event["type"].as_str().unwrap_or("unknown").to_string();

    let mut attributes = HashMap::new();
    attributes.insert(
        "stripe.event_type".to_string(),
        AttrValue::Str(event_type.clone()),
    );
    if let Some(api_version) = event["api_version"].as_str() {
        attributes.insert(
            "stripe.api_version".to_string(),
            AttrValue::Str(api_version.to_string()),
        );
    }

    // Extract customer from common paths
    let customer_id = event["data"]["object"]["customer"]
        .as_str()
        .or_else(|| {
            event["data"]["object"]["id"]
                .as_str()
                .filter(|_| event_type.starts_with("customer."))
        })
        .map(String::from);

    let occurred_at = event["created"]
        .as_i64()
        .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
        .unwrap_or_else(Utc::now);

    let mut measurements = HashMap::new();
    if let Some(amount) = event["data"]["object"]["amount"]
        .as_i64()
        .or_else(|| event["data"]["object"]["amount_paid"].as_i64())
    {
        measurements.insert("stripe.amount_cents".to_string(), amount as f64);
    }

    let env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Event,
        ingested_at: None,
        tenant_id: None,
        source: "stripe".to_string(),
        source_event_id: event["id"].as_str().map(String::from),
        received_via: "webhook".to_string(),
        consent: None,
        resource: None,
        identity: customer_id.map(|id| SignalIdentity {
            distinct_id: Some(id),
            anonymous_id: None,
            session_id: None,
            project_id: None,
        }),
        context: None,
        trace_context: None,
        name: Some(event_type),
        category: None,
        severity: None,
        body: Some(event["data"]["object"].clone()),
        attributes,
        measurements,
        metric: None,
        span: None,
        log: None,
        bug: None,
    };

    vec![env]
}

/// Registry entry for [`crate::adapters::webhook_registry`].
pub struct StripeAdapter;

impl crate::adapters::WebhookAdapter for StripeAdapter {
    fn source(&self) -> &'static str {
        "stripe"
    }
    fn parse(&self, body: &Bytes, sig: Option<&str>, tenant_id: &str) -> Vec<SignalEnvelope> {
        parse(body, sig, tenant_id)
    }
}
