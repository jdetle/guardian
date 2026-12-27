//! s10 source runner. Brings data from other vendors into s10, mostly from
//! blobs in the s10-sources-inbound container.
//!
//! The mode is picked by env vars:
//!   1. Single blob (`S10_BLOB_URL=<url>`): process one blob and exit. Handy
//!      for one-off backfills and tests.
//!   2. Queue drain (`S10_SOURCE_QUEUE=<name>` + `S10_SOURCE_STORAGE=<account>`):
//!      KEDA starts the Container Apps Job when Storage Queue messages arrive.
//!      Each run takes up to `S10_SOURCE_BATCH` messages (default 16),
//!      processes the blob each one points to, and deletes the message if it
//!      worked. Failed messages go back on the queue after a timeout.
//!   3. Pull (`S10_PULL_SOURCE=<source>`): call a vendor API. See the `pull`
//!      module (Meta, Mixpanel, Plausible, Cloudflare, audit).
//!   4. Reverse ETL (`S10_REVERSE_ETL=<vendor>`): send s10 data back to a
//!      vendor. Off unless explicitly turned on; see the `reverse` module.

use anyhow::Context;
use std::env;

mod pull;
mod queue;
mod reverse;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _telemetry = s10_core::observability::init("s10-source-runner", false);

    let ingest_url = env::var("S10_INGEST_URL").context("S10_INGEST_URL required")?;
    let ingest_key = env::var("S10_INGEST_KEY").context("S10_INGEST_KEY required")?;

    if let Ok(blob_url) = env::var("S10_BLOB_URL") {
        tracing::info!(blob_url = %blob_url, "processing single blob");
        process_blob(&blob_url, &ingest_url, &ingest_key).await?;
        return Ok(());
    }

    if let Ok(target) = env::var("S10_REVERSE_ETL") {
        tracing::info!(target=%target, "reverse-ETL mode (gated by S10_CONFIRM_REVERSE_ETL)");
        match target.as_str() {
            "meta-capi" => reverse::meta_capi::run().await?,
            other => anyhow::bail!("unknown S10_REVERSE_ETL target: {other}"),
        }
        return Ok(());
    }

    if let Ok(source) = env::var("S10_PULL_SOURCE") {
        let tenant = env::var("S10_PULL_TENANT").unwrap_or_else(|_| "_default".into());
        tracing::info!(source=%source, tenant=%tenant, "pull mode");
        match source.as_str() {
            "meta" => pull::meta::run(&tenant, &ingest_url, &ingest_key).await?,
            "mixpanel" => pull::mixpanel::run(&tenant, &ingest_url, &ingest_key).await?,
            "plausible" => pull::plausible::run(&tenant, &ingest_url, &ingest_key).await?,
            "cloudflare" => pull::cloudflare::run(&tenant, &ingest_url, &ingest_key).await?,
            "audit" => pull::audit::run(&tenant, &ingest_url, &ingest_key).await?,
            other => anyhow::bail!("unknown S10_PULL_SOURCE: {other}"),
        }
        return Ok(());
    }

    if let (Ok(queue), Ok(account)) = (env::var("S10_SOURCE_QUEUE"), env::var("S10_SOURCE_STORAGE"))
    {
        let batch: usize = env::var("S10_SOURCE_BATCH")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(16);
        let visibility_secs: u32 = env::var("S10_SOURCE_VISIBILITY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(300);
        tracing::info!(queue=%queue, account=%account, batch, "queue-drain mode");
        queue::drain(&account, &queue, batch, visibility_secs, |blob_url| {
            let iu = ingest_url.clone();
            let ik = ingest_key.clone();
            async move { process_blob(&blob_url, &iu, &ik).await }
        })
        .await?;
        return Ok(());
    }

    tracing::warn!(
        "No mode env vars set. Pass one of: S10_BLOB_URL, (S10_SOURCE_QUEUE + S10_SOURCE_STORAGE), S10_PULL_SOURCE."
    );
    Ok(())
}

async fn process_blob(blob_url: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let source = if blob_url.contains("/posthog/") {
        "posthog"
    } else if blob_url.contains("/ga4/") {
        "ga4"
    } else {
        anyhow::bail!("Unknown source prefix in blob URL: {}", blob_url);
    };

    tracing::info!(source = %source, "downloading blob");

    let client = reqwest::Client::new();
    let mut request = client.get(blob_url).header("x-ms-version", "2020-04-08");
    match get_managed_identity_token("https://storage.azure.com/").await {
        Ok(token) => request = request.bearer_auth(token),
        // In Azure a managed identity must work; without one we'd fetch
        // anonymously, get an error page, parse zero rows and delete the
        // queue message as if it had succeeded.
        Err(e) if env::var("IDENTITY_ENDPOINT").is_ok() => return Err(e),
        // Local dev against Azurite has no identity; anonymous is fine there.
        Err(_) => tracing::debug!("no managed identity; fetching blob anonymously"),
    }
    let content = request.send().await?.error_for_status()?.text().await?;
    tracing::info!(source = %source, bytes = content.len(), "blob downloaded");

    // The tenant comes from the runner's ingest key: ingest overwrites
    // whatever tenant the envelope claims, so we don't guess one from the URL.
    let envelopes = match source {
        "posthog" => s10_ingest::adapters::posthog::parse_ndjson(&content, ""),
        _ => s10_ingest::adapters::ga4::parse_ndjson(&content, ""),
    };
    tracing::info!(count = envelopes.len(), source = %source, "parsed envelopes, posting to s10");

    // Fails on any non-2xx, so the queue message is kept and retried.
    pull::post_envelopes(&envelopes, ingest_url, ingest_key).await?;
    tracing::info!("source runner complete");
    Ok(())
}

async fn get_managed_identity_token(resource: &str) -> anyhow::Result<String> {
    let client = reqwest::Client::new();
    let client_id = env::var("AZURE_CLIENT_ID").ok();

    // Container Apps (like App Service) gives you managed identity through
    // IDENTITY_ENDPOINT + IDENTITY_HEADER. The usual VM address 169.254.169.254
    // can't be reached from a Container Apps replica, so use the endpoint when
    // it's there.
    let request = match (env::var("IDENTITY_ENDPOINT"), env::var("IDENTITY_HEADER")) {
        (Ok(endpoint), Ok(header)) => {
            let mut url = format!("{endpoint}?api-version=2019-08-01&resource={resource}");
            if let Some(cid) = &client_id {
                url.push_str(&format!("&client_id={cid}"));
            }
            client.get(&url).header("X-IDENTITY-HEADER", header)
        }
        _ => {
            let mut url = format!(
                "http://169.254.169.254/metadata/identity/oauth2/token?api-version=2018-02-01&resource={resource}"
            );
            if let Some(cid) = &client_id {
                url.push_str(&format!("&client_id={cid}"));
            }
            client.get(&url).header("Metadata", "true")
        }
    };

    let json: serde_json::Value = request.send().await?.error_for_status()?.json().await?;
    json["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("managed identity response had no access_token"))
}
