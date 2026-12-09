//! Runs Lighthouse and axe-core against live URLs.
//!
//! Runs on a schedule (a Container Apps scheduled Job). For each URL in
//! `S10_AUDIT_URLS` it runs the `lighthouse` and `axe` CLIs (both are in the
//! source-runner image), turns their JSON into envelopes with the
//! `lighthouse` / `axe` adapters, and sends them to s10-ingest. If one URL
//! fails, we log it and move on to the next.
//!
//! Required env:
//!   S10_AUDIT_URLS   comma-separated absolute URLs to audit
//! Optional:
//!   S10_AUDIT_SKIP_AXE / S10_AUDIT_SKIP_LIGHTHOUSE  set to "1" to skip a tool

use anyhow::Context;
use s10_ingest::adapters::{axe, lighthouse};
use tokio::process::Command;

use crate::pull::post_envelopes;

pub async fn run(tenant: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let urls_raw = std::env::var("S10_AUDIT_URLS").context("S10_AUDIT_URLS required")?;
    let urls: Vec<&str> = urls_raw
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if urls.is_empty() {
        anyhow::bail!("S10_AUDIT_URLS contained no URLs");
    }

    let skip_axe = std::env::var("S10_AUDIT_SKIP_AXE").as_deref() == Ok("1");
    let skip_lh = std::env::var("S10_AUDIT_SKIP_LIGHTHOUSE").as_deref() == Ok("1");

    let mut total = 0usize;
    for url in urls {
        tracing::info!(url = %url, "auditing");

        if !skip_lh {
            match run_lighthouse(url).await {
                Ok(json) => {
                    let envs = lighthouse::parse_report(&json, url, tenant);
                    total += envs.len();
                    if let Err(e) = post_envelopes(&envs, ingest_url, ingest_key).await {
                        tracing::warn!(url = %url, error = %e, "lighthouse post failed");
                    }
                }
                Err(e) => tracing::warn!(url = %url, error = %e, "lighthouse run failed"),
            }
        }

        if !skip_axe {
            match run_axe(url).await {
                Ok(json) => {
                    let envs = axe::parse_results(&json, url, tenant);
                    total += envs.len();
                    if let Err(e) = post_envelopes(&envs, ingest_url, ingest_key).await {
                        tracing::warn!(url = %url, error = %e, "axe post failed");
                    }
                }
                Err(e) => tracing::warn!(url = %url, error = %e, "axe run failed"),
            }
        }
    }

    tracing::info!(total, "synthetic audit complete");
    Ok(())
}

const CHROME_FLAGS: &str = "--headless=new --no-sandbox --disable-gpu --disable-dev-shm-usage";

async fn run_lighthouse(url: &str) -> anyhow::Result<String> {
    let output = Command::new("lighthouse")
        .arg(url)
        .arg("--output=json")
        .arg("--output-path=stdout")
        .arg("--quiet")
        .arg(format!("--chrome-flags={CHROME_FLAGS}"))
        .output()
        .await
        .context("spawn lighthouse")?;
    if !output.status.success() {
        anyhow::bail!(
            "lighthouse exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn run_axe(url: &str) -> anyhow::Result<String> {
    let output = Command::new("axe")
        .arg(url)
        .arg("--stdout")
        .arg(format!("--chrome-options={CHROME_FLAGS}"))
        .output()
        .await
        .context("spawn axe")?;
    if !output.status.success() {
        anyhow::bail!(
            "axe exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
