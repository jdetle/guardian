//! Sends s10 conversions back to the Meta Conversions API.
//!
//! Reads conversion envelopes (kind=event, name=purchase|signup|...) for a
//! time window from s10-query, sends them in batches of up to 1000, and waits
//! between batches to stay under Meta's limit of 5 requests a second per
//! access token. Each batch is POSTed to
//! `/v20.0/<pixel_id>/events?access_token=<token>`.
//!
//! Required env:
//!   META_CAPI_PIXEL_ID
//!   META_CAPI_ACCESS_TOKEN  (KV-backed system user token)
//!   META_CAPI_QUERY_URL     (s10-query endpoint that returns NDJSON envelopes)
//!   META_CAPI_QUERY_BEARER  (s10-query bearer for the platform tenant)
//!   META_CAPI_WINDOW_HOURS  (default 1)
//!
//! Won't run unless all three checks in `reverse/mod.rs` pass.

use anyhow::Context;
use serde_json::json;
use std::time::Duration;

use super::{assert_confirmed, assert_enabled_in_registry, ReverseEtlError};

const MAX_BATCH: usize = 1000;
const MIN_INTERVAL: Duration = Duration::from_millis(200); // 5 req/s

pub async fn run() -> Result<(), ReverseEtlError> {
    assert_confirmed()?;
    assert_enabled_in_registry("meta-capi")?;

    let pixel = std::env::var("META_CAPI_PIXEL_ID")
        .map_err(|_| ReverseEtlError::Config("META_CAPI_PIXEL_ID required".into()))?;
    let token = std::env::var("META_CAPI_ACCESS_TOKEN")
        .map_err(|_| ReverseEtlError::Config("META_CAPI_ACCESS_TOKEN required".into()))?;
    let query_url = std::env::var("META_CAPI_QUERY_URL")
        .map_err(|_| ReverseEtlError::Config("META_CAPI_QUERY_URL required".into()))?;
    let query_bearer = std::env::var("META_CAPI_QUERY_BEARER")
        .map_err(|_| ReverseEtlError::Config("META_CAPI_QUERY_BEARER required".into()))?;
    let hours: i64 = std::env::var("META_CAPI_WINDOW_HOURS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);

    let client = reqwest::Client::new();

    // Pull NDJSON envelopes the s10-query endpoint exposes for reverse ETL.
    let qresp = client
        .get(format!("{query_url}?since_hours={hours}&kind=event"))
        .header("Authorization", format!("Bearer {query_bearer}"))
        .send()
        .await?
        .error_for_status()?;
    let body = qresp.text().await?;
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    tracing::info!(
        count = lines.len(),
        hours,
        "fetched envelopes for reverse ETL"
    );

    let post_url = format!("https://graph.facebook.com/v20.0/{pixel}/events?access_token={token}");
    let mut sent = 0usize;
    let mut last_post = std::time::Instant::now()
        .checked_sub(MIN_INTERVAL)
        .unwrap_or_else(std::time::Instant::now);

    for chunk in lines.chunks(MAX_BATCH) {
        let data: Vec<_> = chunk
            .iter()
            .filter_map(|l| envelope_to_capi_event(l).ok())
            .collect();
        if data.is_empty() {
            continue;
        }

        let elapsed = last_post.elapsed();
        if elapsed < MIN_INTERVAL {
            tokio::time::sleep(MIN_INTERVAL - elapsed).await;
        }
        last_post = std::time::Instant::now();

        let payload = json!({ "data": data });
        let resp = client.post(&post_url).json(&payload).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            tracing::warn!(?status, body, "meta CAPI rejected batch");
            // Keep going with the next batch. Meta reports results per event
            // even when some fail, and retrying here would re-send the whole
            // window.
            continue;
        }
        sent += data.len();
    }
    tracing::info!(sent, "meta CAPI reverse ETL complete");
    Ok(())
}

/// Turn one s10 envelope JSON line into a Meta CAPI event. Missing fields are
/// just left out; this never panics.
fn envelope_to_capi_event(line: &str) -> Result<serde_json::Value, anyhow::Error> {
    let v: serde_json::Value = serde_json::from_str(line).context("envelope parse")?;
    let event_name = v["name"].as_str().unwrap_or("CustomEvent").to_string();
    let event_time = v["occurred_at"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp())
        .unwrap_or_else(|| chrono::Utc::now().timestamp());
    let event_id = v["signal_id"].as_str().unwrap_or("").to_string();

    let mut user_data = serde_json::Map::new();
    if let Some(em_hash) = v.pointer("/identity/email_sha256").and_then(|x| x.as_str()) {
        user_data.insert("em".into(), json!([em_hash]));
    }
    if let Some(ph_hash) = v.pointer("/identity/phone_sha256").and_then(|x| x.as_str()) {
        user_data.insert("ph".into(), json!([ph_hash]));
    }
    if let Some(ip) = v.pointer("/context/ip").and_then(|x| x.as_str()) {
        user_data.insert("client_ip_address".into(), json!(ip));
    }
    if let Some(ua) = v.pointer("/context/user_agent").and_then(|x| x.as_str()) {
        user_data.insert("client_user_agent".into(), json!(ua));
    }

    let mut custom_data = serde_json::Map::new();
    if let Some(value) = v.pointer("/measurements/value").and_then(|x| x.as_f64()) {
        custom_data.insert("value".into(), json!(value));
    }
    if let Some(currency) = v.pointer("/attributes/currency").and_then(|x| x.as_str()) {
        custom_data.insert("currency".into(), json!(currency));
    }

    Ok(json!({
        "event_name": event_name,
        "event_time": event_time,
        "event_id": event_id,
        "action_source": "website",
        "user_data": user_data,
        "custom_data": custom_data,
    }))
}
