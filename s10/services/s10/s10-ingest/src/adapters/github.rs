//! GitHub webhook adapter.
//! Maps push/pull_request/workflow_run/deployment_status to SignalEnvelopes.
//!
//! Checks the X-Hub-Signature-256 header (see
//! https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries).
//! The shared secret is in `GITHUB_WEBHOOK_SECRET`. If it isn't set, every
//! request is accepted (for local dev). If it is set, a request with a
//! missing or wrong signature produces no envelopes, so nothing is written.

use bytes::Bytes;
use chrono::Utc;
use hmac::{Hmac, Mac};
use s10_schema::envelope::{AttrValue, SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;
use sha2::Sha256;
use std::collections::HashMap;

/// Verify GitHub X-Hub-Signature-256. Returns Ok if valid or if no secret configured.
/// Header format: `sha256=<hex>`.
pub fn verify_signature(body: &[u8], sig_header: Option<&str>) -> Result<(), &'static str> {
    let secret = std::env::var("GITHUB_WEBHOOK_SECRET").unwrap_or_default();
    if secret.is_empty() {
        return Ok(()); // not configured — permissive for dev
    }
    let sig_header = sig_header.ok_or("missing X-Hub-Signature-256 header")?;
    let provided = sig_header
        .strip_prefix("sha256=")
        .ok_or("X-Hub-Signature-256 missing sha256= prefix")?;

    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| "hmac init failed")?;
    mac.update(body);
    let expected = hex::encode(mac.finalize().into_bytes());

    // Compare without stopping at the first wrong byte, so timing doesn't
    // leak how much matched. Checking the length first is fine: both sides
    // are fixed-length hex.
    if expected.len() != provided.len() {
        return Err("GitHub signature length mismatch");
    }
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(provided.bytes()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err("GitHub signature mismatch");
    }
    Ok(())
}

pub fn parse(body: &Bytes, sig: Option<&str>, _tenant_id: &str) -> Vec<SignalEnvelope> {
    if let Err(e) = verify_signature(body, sig) {
        tracing::warn!(error=%e, "GitHub signature verification failed");
        return vec![];
    }
    let event: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    // GitHub puts the event type in the X-GitHub-Event header, which we don't
    // get here. So we work it out from the shape of the payload, plus its
    // `action` field.
    let action = event["action"].as_str().unwrap_or("unknown");
    let repo = event["repository"]["full_name"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();

    let event_name = if event["ref"].is_string() {
        "github.push".to_string()
    } else if event["pull_request"].is_object() {
        format!("github.pull_request.{}", action)
    } else if event["workflow_run"].is_object() {
        format!(
            "github.workflow_run.{}",
            event["workflow_run"]["conclusion"]
                .as_str()
                .unwrap_or(action)
        )
    } else if event["deployment_status"].is_object() {
        format!(
            "github.deployment_status.{}",
            event["deployment_status"]["state"]
                .as_str()
                .unwrap_or("unknown")
        )
    } else {
        format!("github.{}", action)
    };

    let occurred_at = event["workflow_run"]["updated_at"]
        .as_str()
        .or_else(|| event["pull_request"]["updated_at"].as_str())
        .or_else(|| event["deployment_status"]["updated_at"].as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);

    let mut attributes = HashMap::new();
    attributes.insert("github.repo".to_string(), AttrValue::Str(repo));
    if let Some(sender) = event["sender"]["login"].as_str() {
        attributes.insert(
            "github.actor".to_string(),
            AttrValue::Str(sender.to_string()),
        );
    }
    if let Some(sha) = event["after"]
        .as_str()
        .or_else(|| event["pull_request"]["head"]["sha"].as_str())
    {
        attributes.insert("github.sha".to_string(), AttrValue::Str(sha.to_string()));
    }

    let env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Event,
        ingested_at: None,
        tenant_id: None,
        source: "github".to_string(),
        source_event_id: event["delivery"].as_str().map(String::from),
        received_via: "webhook".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some(event_name),
        category: None,
        severity: None,
        body: Some(event),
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
pub struct GithubAdapter;

impl crate::adapters::WebhookAdapter for GithubAdapter {
    fn source(&self) -> &'static str {
        "github"
    }
    fn parse(&self, body: &Bytes, sig: Option<&str>, tenant_id: &str) -> Vec<SignalEnvelope> {
        parse(body, sig, tenant_id)
    }
}
