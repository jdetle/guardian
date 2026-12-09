//! Background-refreshed snapshot of per-tenant signal counts.
//!
//! Working out per-tenant counts is slow on a big table. Doing it on every
//! `/v1/admin/tenants` request took minutes, the Container Apps ingress gave
//! up with a 504 after 240s, and every console page waited on it. The numbers
//! change slowly and nobody needs them to the exact row, so we compute them in
//! the background and serve them from memory.
//!
//! The first request after boot waits for one computation. Every later request
//! gets the last snapshot straight away. A background task recomputes on a
//! timer and swaps the new snapshot in, so a failed or slow refresh never
//! throws away a good one.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use s10_core::store::{RawStore, TenantSummary};

/// How often the refresher recomputes the snapshot.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct Snapshot {
    computed_at: Instant,
    tenants: Vec<TenantSummary>,
}

#[derive(Default)]
pub struct TenantsCache {
    inner: RwLock<Option<Snapshot>>,
    /// Held while computing, so a burst of requests on a cold cache runs the
    /// slow query once, not once per request. Otherwise we'd get the very
    /// 504s this cache is here to stop.
    refreshing: tokio::sync::Mutex<()>,
}

impl TenantsCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Age of the served snapshot, if any. Exposed on the response so a reader
    /// can tell "fresh" from "last known".
    pub fn age(&self) -> Option<Duration> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.computed_at.elapsed()))
    }

    fn snapshot(&self) -> Option<Vec<TenantSummary>> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.tenants.clone()))
    }

    fn store_snapshot(&self, tenants: Vec<TenantSummary>) {
        if let Ok(mut g) = self.inner.write() {
            *g = Some(Snapshot {
                computed_at: Instant::now(),
                tenants,
            });
        }
    }

    /// Recompute from the store and replace the snapshot. On error the previous
    /// snapshot is left in place.
    pub async fn refresh(&self, store: &dyn RawStore) -> anyhow::Result<()> {
        let _one_at_a_time = self.refreshing.lock().await;
        self.refresh_locked(store).await
    }

    async fn refresh_locked(&self, store: &dyn RawStore) -> anyhow::Result<()> {
        let started = Instant::now();
        let tenants = store.list_tenants().await?;
        tracing::info!(
            tenants = tenants.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "tenant summary refreshed"
        );
        self.store_snapshot(tenants);
        Ok(())
    }

    /// The current snapshot, computing one synchronously only when none exists
    /// yet (first request after boot, before the refresher has run).
    pub async fn get(&self, store: &dyn RawStore) -> anyhow::Result<Vec<TenantSummary>> {
        if let Some(t) = self.snapshot() {
            return Ok(t);
        }
        let _one_at_a_time = self.refreshing.lock().await;
        // Someone else may have filled it while we waited for the lock.
        if let Some(t) = self.snapshot() {
            return Ok(t);
        }
        self.refresh_locked(store).await?;
        Ok(self.snapshot().unwrap_or_default())
    }

    /// Spawn the periodic refresher. Runs one refresh immediately so the first
    /// request usually finds a snapshot, then every `interval`.
    pub fn spawn_refresher(self: Arc<Self>, store: Arc<dyn RawStore>, interval: Duration) {
        tokio::spawn(async move {
            loop {
                if let Err(e) = self.refresh(store.as_ref()).await {
                    tracing::warn!(error = %e, "tenant summary refresh failed; keeping last snapshot");
                }
                tokio::time::sleep(interval).await;
            }
        });
    }
}
