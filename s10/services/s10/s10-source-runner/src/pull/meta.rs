//! Meta Marketing API Insights pull worker.
//!
//! Calls /v20.0/act_<account>/insights for a date range, turns each row into
//! envelopes with `s10_ingest::adapters::meta`, sends them to s10-ingest, and
//! moves the cursor forward.
//!
//! Required env:
//!   META_ACCESS_TOKEN   long-lived system user token (KV-backed)
//!   META_AD_ACCOUNT     numeric ad account id (no `act_` prefix)
//!   META_FIELDS         comma-separated insight fields, default below
//! Optional:
//!   META_TIME_INCREMENT default `1` (daily breakdown)
//!   META_LIMIT          rows per page, default 100
//!   META_RETRIES        max 429/5xx retries, default 5
//!
//! Rate limits: Meta limits calls per app. We wait 200ms between pages and
//! back off on 429.

use anyhow::Context;
use chrono::Utc;
use s10_ingest::adapters::meta as adapter;
use serde_json::Value;

use crate::pull::{backoff_sleep, post_envelopes, WatermarkClient};

const DEFAULT_FIELDS: &str = "campaign_id,adset_id,ad_id,date_start,impressions,reach,spend,clicks";

pub async fn run(tenant: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let token = std::env::var("META_ACCESS_TOKEN").context("META_ACCESS_TOKEN required")?;
    let account = std::env::var("META_AD_ACCOUNT").context("META_AD_ACCOUNT required")?;
    let fields = std::env::var("META_FIELDS").unwrap_or_else(|_| DEFAULT_FIELDS.into());
    let time_increment = std::env::var("META_TIME_INCREMENT").unwrap_or_else(|_| "1".into());
    let limit: usize = std::env::var("META_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let max_retries: u32 = std::env::var("META_RETRIES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);

    let wc = WatermarkClient::new("meta", tenant);
    let last = wc.read_cursor().await?;
    let until_date = Utc::now().format("%Y-%m-%d").to_string();
    let since_date = if last.is_empty() {
        // Cold start: pull last 7 days only.
        Utc::now()
            .date_naive()
            .checked_sub_days(chrono::Days::new(7))
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| until_date.clone())
    } else {
        last.clone()
    };

    tracing::info!(account=%account, since=%since_date, until=%until_date, "meta pull window");

    let mut url = format!(
        "https://graph.facebook.com/v20.0/act_{account}/insights\
        ?fields={fields}\
        &time_increment={time_increment}\
        &limit={limit}\
        &time_range={{\"since\":\"{since_date}\",\"until\":\"{until_date}\"}}\
        &access_token={token}"
    );

    let client = reqwest::Client::new();
    let mut total = 0usize;
    let mut attempt = 0u32;
    loop {
        let resp = client.get(&url).send().await?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            if attempt >= max_retries {
                anyhow::bail!("meta exhausted retries at status {}", status);
            }
            tracing::warn!(?status, attempt, "meta backoff");
            backoff_sleep(attempt).await;
            attempt += 1;
            continue;
        }
        attempt = 0;
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("meta {}: {}", status, body);
        }
        let body = resp.text().await?;
        let envelopes = adapter::parse_insights_response(&body, tenant);
        let count = envelopes.len();
        total += count;
        post_envelopes(&envelopes, ingest_url, ingest_key).await?;
        tracing::info!(count, "meta page parsed and posted");

        // Follow cursors.next until there isn't one.
        let parsed: Value = serde_json::from_str(&body)?;
        let next = parsed["paging"]["next"].as_str().map(String::from);
        match next {
            Some(n) => {
                url = n;
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            None => break,
        }
    }

    wc.write_cursor(&until_date).await?;
    tracing::info!(total, until=%until_date, "meta pull complete");
    Ok(())
}
