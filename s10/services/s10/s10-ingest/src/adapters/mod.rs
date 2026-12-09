pub mod axe;
pub mod ga4;
pub mod github;
pub mod lighthouse;
pub mod meta;
pub mod mixpanel;
pub mod plausible;
pub mod posthog;
pub mod segment;
pub mod sentry;
pub mod stripe;

use crate::AppState;
use bytes::Bytes;
use s10_core::raw_row::RawEnvelopeRow;
use s10_schema::consent;
use s10_schema::envelope::SignalEnvelope;

/// A webhook-delivered source adapter.
///
/// To add a vendor, implement this trait on a unit struct in the vendor's
/// adapter module and add it to [`webhook_registry`]. That's all: routing
/// reads from the registry, so nothing else needs to change.
pub trait WebhookAdapter: Send + Sync {
    /// Vendor key, as it appears in the `POST /v2/sources/{source}/webhook`
    /// path and in `services/s10-sources/registry.yaml`.
    fn source(&self) -> &'static str;

    /// Verify the request signature and map the body to envelopes.
    /// Returns an empty vec when verification fails or the body is unparseable.
    fn parse(&self, body: &Bytes, sig: Option<&str>, tenant_id: &str) -> Vec<SignalEnvelope>;
}

/// All registered webhook adapters. Append here to onboard a new vendor.
pub fn webhook_registry() -> &'static [&'static dyn WebhookAdapter] {
    &[
        &stripe::StripeAdapter,
        &segment::SegmentAdapter,
        &github::GithubAdapter,
    ]
}

/// Find the adapter for a webhook source name, if we have one.
pub fn lookup(source: &str) -> Option<&'static dyn WebhookAdapter> {
    webhook_registry()
        .iter()
        .copied()
        .find(|a| a.source() == source)
}

/// Hand a webhook body to its adapter, then save the envelopes it returns.
/// Consent for the source is checked before the WAL write.
pub async fn dispatch_webhook(
    source: &str,
    body: &Bytes,
    sig: Option<&str>,
    tenant_id: &str,
    state: &AppState,
) {
    let Some(adapter) = lookup(source) else {
        tracing::warn!(source = %source, "unknown webhook source");
        return;
    };

    for mut env in adapter.parse(body, sig, tenant_id) {
        env.inject_server_fields(tenant_id);

        if !consent::allows(&env) {
            tracing::debug!(source = %source, "envelope dropped — consent withheld");
            continue;
        }

        let env_json = match serde_json::to_string(&env) {
            Ok(j) => j,
            Err(e) => {
                tracing::warn!(error=%e, "envelope serialize failed");
                continue;
            }
        };
        if let Err(e) = state.wal.append(tenant_id, env_json.as_bytes()).await {
            tracing::warn!(error=%e, "WAL write failed in webhook dispatch");
            continue;
        }
        let row = RawEnvelopeRow::from_envelope(tenant_id, &env, env_json);
        if let Err(e) = state.store.insert_raw(&row).await {
            tracing::warn!(error=%e, "store write failed in webhook dispatch");
        }
    }
}
