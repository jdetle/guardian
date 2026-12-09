//! Mixpanel raw-event Export API pull worker.
//!
//! Mixpanel's /api/2.0/export endpoint streams NDJSON for a given date
//! range. We pull from the previous cursor to today on each run, so runs
//! overlap. Postgres drops the repeats: each event carries Mixpanel's
//! `$insert_id` as `source_event_id`, and `(tenant, source, source_event_id)`
//! is unique.
//!
//! Required env:
//!   MIXPANEL_PROJECT_ID
//!   MIXPANEL_SERVICE_TOKEN     OAuth-style service account token
//! Optional:
//!   MIXPANEL_FROM              YYYY-MM-DD (overrides cursor)
//!   MIXPANEL_TO                YYYY-MM-DD
//!   MIXPANEL_RETRIES           default 5

use anyhow::Context;
use chrono::Utc;
use s10_ingest::adapters::mixpanel as adapter;

use crate::pull::{backoff_sleep, post_envelopes, WatermarkClient};

pub async fn run(tenant: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let project = std::env::var("MIXPANEL_PROJECT_ID").context("MIXPANEL_PROJECT_ID required")?;
    let token =
        std::env::var("MIXPANEL_SERVICE_TOKEN").context("MIXPANEL_SERVICE_TOKEN required")?;
    let max_retries: u32 = std::env::var("MIXPANEL_RETRIES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);

    let wc = WatermarkClient::new("mixpanel", tenant);
    let to =
        std::env::var("MIXPANEL_TO").unwrap_or_else(|_| Utc::now().format("%Y-%m-%d").to_string());
    let from = std::env::var("MIXPANEL_FROM").unwrap_or_else(|_| {
        // Read previous cursor; default to yesterday on cold start.
        let prev = std::fs::read_to_string(wc.cursor_path()).unwrap_or_default();
        if prev.trim().is_empty() {
            Utc::now()
                .date_naive()
                .checked_sub_days(chrono::Days::new(1))
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| to.clone())
        } else {
            prev.trim().to_string()
        }
    });

    tracing::info!(project=%project, from=%from, to=%to, "mixpanel pull window");

    let url = format!(
        "https://data.mixpanel.com/api/2.0/export?from_date={from}&to_date={to}&project_id={project}"
    );
    let client = reqwest::Client::new();
    let mut attempt = 0u32;
    let body = loop {
        let resp = client
            .get(&url)
            .header(
                "Authorization",
                format!("Basic {}", base64_basic(&token, "")),
            )
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            if attempt >= max_retries {
                anyhow::bail!("mixpanel exhausted retries at {}", status);
            }
            tracing::warn!(?status, attempt, "mixpanel backoff");
            backoff_sleep(attempt).await;
            attempt += 1;
            continue;
        }
        if !status.is_success() {
            let b = resp.text().await.unwrap_or_default();
            anyhow::bail!("mixpanel {}: {}", status, b);
        }
        break resp.text().await?;
    };

    // Stream NDJSON in 1k-row batches to keep memory bounded.
    let mut envelopes = Vec::with_capacity(1000);
    let mut total = 0usize;
    for line in body.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(e) = adapter::parse_line(line, tenant) {
            envelopes.push(e);
        }
        if envelopes.len() >= 1000 {
            total += envelopes.len();
            post_envelopes(&envelopes, ingest_url, ingest_key).await?;
            envelopes.clear();
        }
    }
    total += envelopes.len();
    post_envelopes(&envelopes, ingest_url, ingest_key).await?;

    wc.write_cursor(&to).await?;
    tracing::info!(total, to=%to, "mixpanel pull complete");
    Ok(())
}

fn base64_basic(user: &str, pass: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.encode(format!("{user}:{pass}"))
}
