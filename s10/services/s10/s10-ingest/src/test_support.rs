//! `TestApp`: a real s10-ingest server on a random local port, backed by an
//! in-memory store and a throwaway WAL directory. Only built with the
//! `test-support` feature (the crate's own tests turn it on).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use reqwest::Method;
use s10_core::config::S10Config;
use s10_core::store::RawStore;
use s10_core::testing::MemoryStore;
use s10_core::wal::WalWriter;
use tokio::net::TcpListener;

/// The one ingest key `TestApp` accepts. It belongs to tenant `test-tenant`.
pub const TEST_KEY: &str = "s10_ingest_test_abc123";
pub const TEST_TENANT: &str = "test-tenant";

pub struct TestResponse {
    pub status: u16,
    pub body: bytes::Bytes,
}

impl TestResponse {
    /// The body as JSON, or `null` if it isn't JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

pub struct TestApp {
    addr: SocketAddr,
    store: MemoryStore,
    client: reqwest::Client,
    /// Holding this keeps the WAL directory alive; it's deleted on drop.
    wal_dir: tempfile::TempDir,
}

impl TestApp {
    pub async fn spawn() -> Self {
        let store = MemoryStore::new();
        let wal_dir = tempfile::TempDir::new().unwrap();

        let config = Arc::new(S10Config {
            service_name: "s10-ingest-test".to_string(),
            environment: "test".to_string(),
            ingest_keys: HashMap::from([(TEST_TENANT.to_string(), TEST_KEY.to_string())]),
            ..S10Config::default()
        });

        let store_arc: Arc<dyn RawStore> = Arc::new(store.clone());
        let app =
            crate::server::build_app_with_mocks(config, WalWriter::new(wal_dir.path()), store_arc);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        TestApp {
            addr,
            store,
            client: reqwest::Client::new(),
            wal_dir,
        }
    }

    /// Loopback endpoint for tests that need control over HTTP framing.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Send any request. `headers` are `(name, value)` pairs.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: impl Into<reqwest::Body>,
    ) -> TestResponse {
        let mut req = self
            .client
            .request(method, format!("http://{}{}", self.addr, path))
            .body(body);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        let body = resp.bytes().await.unwrap();
        TestResponse { status, body }
    }

    /// POST an NDJSON batch to `/v2/envelopes` with `key` as the bearer token.
    pub async fn post_envelopes_v2(&self, key: &str, body: String) -> TestResponse {
        let auth = format!("Bearer {key}");
        self.request(
            Method::POST,
            "/v2/envelopes",
            &[
                ("authorization", &auth),
                ("content-type", "application/x-ndjson"),
            ],
            body,
        )
        .await
    }

    /// The in-memory store, for checking what was written.
    pub fn mock_store(&self) -> &MemoryStore {
        &self.store
    }

    /// Where this app writes its WAL.
    pub fn wal_path(&self) -> &std::path::Path {
        self.wal_dir.path()
    }
}
