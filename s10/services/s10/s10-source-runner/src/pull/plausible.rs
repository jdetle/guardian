//! Plausible Analytics Stats API pull worker.
//!
//! Calls /api/v1/stats/timeseries from the cursor up to today, turns each daily
//! row into `kind=metric` envelopes with `s10_ingest::adapters::plausible`,
//! sends them to s10-ingest, and moves the cursor forward. Pulling the same
//! days again is safe: duplicates are dropped by `(plausible, site:date)`.
//!
//! Required env:
//!   PLAUSIBLE_API_KEY    Stats API key (KV-backed)
//!   PLAUSIBLE_SITE_ID    site domain, e.g. `jdetle.com`
//! Optional:
//!   PLAUSIBLE_BASE_URL   default `https://plausible.io` (set for self-hosted)
//!   PLAUSIBLE_METRICS    comma-separated metrics, default below
//!   PLAUSIBLE_RETRIES    max 429/5xx retries, default 5

use anyhow::Context;
use chrono::Utc;
use s10_ingest::adapters::plausible as adapter;

use crate::pull::{backoff_sleep, post_envelopes, WatermarkClient};

const DEFAULT_METRICS: &str = "visitors,pageviews,visits,bounce_rate,visit_duration";

pub async fn run(tenant: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let api_key = std::env::var("PLAUSIBLE_API_KEY").context("PLAUSIBLE_API_KEY required")?;
    let site_id = std::env::var("PLAUSIBLE_SITE_ID").context("PLAUSIBLE_SITE_ID required")?;
    let base_url =
        std::env::var("PLAUSIBLE_BASE_URL").unwrap_or_else(|_| "https://plausible.io".into());
    let metrics = std::env::var("PLAUSIBLE_METRICS").unwrap_or_else(|_| DEFAULT_METRICS.into());
    let max_retries: u32 = std::env::var("PLAUSIBLE_RETRIES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);

    let wc = WatermarkClient::new("plausible", tenant);
    let last = wc.read_cursor().await?;
    let until_date = Utc::now().format("%Y-%m-%d").to_string();
    let since_date = if last.trim().is_empty() {
        Utc::now()
            .date_naive()
            .checked_sub_days(chrono::Days::new(7))
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| until_date.clone())
    } else {
        last.trim().to_string()
    };

    tracing::info!(site=%site_id, since=%since_date, until=%until_date, "plausible pull window");

    let url = format!(
        "{base_url}/api/v1/stats/timeseries\
        ?site_id={site_id}\
        &period=custom\
        &date={since_date},{until_date}\
        &metrics={metrics}"
    );

    let client = reqwest::Client::new();
    let mut attempt = 0u32;
    let body = loop {
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {api_key}"))
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            if attempt >= max_retries {
                anyhow::bail!("plausible exhausted retries at {}", status);
            }
            tracing::warn!(?status, attempt, "plausible backoff");
            backoff_sleep(attempt).await;
            attempt += 1;
            continue;
        }
        if !status.is_success() {
            let b = resp.text().await.unwrap_or_default();
            anyhow::bail!("plausible {}: {}", status, b);
        }
        break resp.text().await?;
    };

    let envelopes = adapter::parse_timeseries(&body, &site_id, tenant);
    let total = envelopes.len();
    post_envelopes(&envelopes, ingest_url, ingest_key).await?;

    wc.write_cursor(&until_date).await?;
    tracing::info!(total, until=%until_date, "plausible pull complete");
    Ok(())
}
