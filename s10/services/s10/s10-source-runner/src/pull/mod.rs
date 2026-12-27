//! Pull workers for vendors that can't export to Blob storage.
//!
//! One sub-module per vendor. Each has a `run(tenant, ingest_url, ingest_key)`
//! and main.rs picks one based on `S10_PULL_SOURCE`.
//!
//! The cursor lives in `/tmp/s10-cursor-<source>-<tenant>`. The pull Jobs
//! have no volume mounted there, so in production every run starts cold and
//! re-pulls its default look-back. That's safe only because every source sets
//! a stable `source_event_id` and Postgres ignores repeats.

use std::time::Duration;

pub mod audit;
pub mod cloudflare;
pub mod meta;
pub mod mixpanel;
pub mod plausible;

pub struct WatermarkClient {
    pub source: String,
    pub tenant_id: String,
}

impl WatermarkClient {
    pub fn new(source: &str, tenant_id: &str) -> Self {
        Self {
            source: source.to_string(),
            tenant_id: tenant_id.to_string(),
        }
    }

    pub fn cursor_path(&self) -> String {
        format!("/tmp/s10-cursor-{}-{}", self.source, self.tenant_id)
    }

    pub async fn read_cursor(&self) -> anyhow::Result<String> {
        Ok(std::fs::read_to_string(self.cursor_path()).unwrap_or_default())
    }

    pub async fn write_cursor(&self, cursor: &str) -> anyhow::Result<()> {
        std::fs::write(self.cursor_path(), cursor)?;
        Ok(())
    }
}

/// Exponential backoff with jitter, capped at 5 minutes.
pub async fn backoff_sleep(attempt: u32) {
    let base = Duration::from_secs(30);
    let cap = Duration::from_secs(300);
    let delay = std::cmp::min(base * 2u32.saturating_pow(attempt), cap);
    let jitter_ms = rand_u64() % 5000;
    tokio::time::sleep(delay + Duration::from_millis(jitter_ms)).await;
}

fn rand_u64() -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::SystemTime;
    let mut h = DefaultHasher::new();
    SystemTime::now().hash(&mut h);
    h.finish()
}

/// Sends envelopes to s10-ingest. Used by every pull worker.
pub(crate) async fn post_envelopes(
    envelopes: &[s10_schema::envelope::SignalEnvelope],
    ingest_url: &str,
    ingest_key: &str,
) -> anyhow::Result<()> {
    if envelopes.is_empty() {
        return Ok(());
    }
    let client = reqwest::Client::new();
    for chunk in envelopes.chunks(100) {
        let ndjson: String = chunk
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect::<Vec<_>>()
            .join("\n");
        let res = client
            .post(format!("{}/v2/envelopes", ingest_url.trim_end_matches('/')))
            .header("Authorization", format!("Bearer {}", ingest_key))
            .header("Content-Type", "application/x-ndjson")
            .body(ndjson)
            .send()
            .await?;
        if !res.status().is_success() {
            let s = res.status();
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("ingest POST {}: {}", s, body);
        }
    }
    Ok(())
}
