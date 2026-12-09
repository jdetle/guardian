//! Shared harness: the real s10-query router on a random port, with an
//! in-memory store and a fixed set of keys.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use s10_core::config::{RbacKeyEntry, S10Config};
use s10_core::testing::MemoryStore;
use s10_query::{build_router, AppState};
use serde_json::{json, Value};

pub const ADMIN: &str = "admin-key";
pub const QUERY: &str = "acme-query-key";
pub const OTHER_QUERY: &str = "other-query-key";
pub const VIEWER_U1: &str = "viewer-u1";

pub struct App {
    pub base: String,
    pub store: MemoryStore,
    pub http: reqwest::Client,
}

impl App {
    pub async fn spawn() -> Self {
        let config = S10Config {
            admin_keys: [ADMIN.to_string()].into(),
            query_keys: HashMap::from([
                ("acme".to_string(), QUERY.to_string()),
                ("other".to_string(), OTHER_QUERY.to_string()),
            ]),
            rbac_keys: vec![RbacKeyEntry {
                key: VIEWER_U1.into(),
                tenant: "acme".into(),
                role: "viewer".into(),
                subject: Some("u1".into()),
            }],
            ..S10Config::default()
        };
        let store = MemoryStore::new();
        let app = build_router(AppState::new(config, Arc::new(store.clone())));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        App {
            base: format!("http://{addr}"),
            store,
            http: reqwest::Client::new(),
        }
    }

    pub async fn get(&self, key: &str, path: &str) -> (u16, Value) {
        let resp = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(key)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    /// GET with extra headers.
    pub async fn get_with(&self, key: &str, path: &str, headers: &[(&str, &str)]) -> (u16, Value) {
        let mut req = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(key);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    /// POST JSON.
    pub async fn post(&self, key: &str, path: &str, body: Value) -> (u16, Value) {
        let resp = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(key)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    pub async fn seed_bug(&self, signal_id: &str, owner: &str) {
        self.store
            .seed(
                "acme",
                "bug",
                json!({
                    "signal_id": signal_id,
                    "kind": "bug",
                    "name": "TypeError",
                    "identity": {"distinct_id": owner},
                    "bug": {"stack": "secret stack"},
                }),
            )
            .await;
    }
}
