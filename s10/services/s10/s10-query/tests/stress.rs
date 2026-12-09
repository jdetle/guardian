//! Load tests: many requests at once, checking nothing is lost or repeated.

use std::sync::Arc;
use std::time::Duration;

use s10_core::testing::MemoryStore;
use s10_query::tenants_cache::TenantsCache;

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn cold_tenants_cache_runs_the_slow_query_once_under_a_burst() {
    // After a deploy the console fires many /v1/admin/tenants at once. The
    // query behind it is slow, so it must run once, not once per request.
    let store = Arc::new(MemoryStore::new().with_list_tenants_delay(Duration::from_millis(200)));
    store
        .seed("acme", "event", serde_json::json!({"signal_id": "a"}))
        .await;
    let cache = Arc::new(TenantsCache::new());

    let mut tasks = Vec::new();
    for _ in 0..50 {
        let (cache, store) = (cache.clone(), store.clone());
        tasks.push(tokio::spawn(async move {
            cache.get(store.as_ref()).await.unwrap()
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap().len(), 1);
    }
    assert_eq!(
        store.list_tenants_calls(),
        1,
        "stampede: the slow query ran per request"
    );
}
