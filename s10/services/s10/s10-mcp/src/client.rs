//! Thin HTTP client for the s10-query admin API. Every call carries the
//! cross-tenant admin bearer key.

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::mode::ActiveMode;

#[derive(Clone)]
pub struct S10Client {
    http: reqwest::Client,
    base: String,
    admin_key: String,
}

impl S10Client {
    pub fn new(base_url: impl Into<String>, admin_key: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base: base_url.into().trim_end_matches('/').to_string(),
            admin_key: admin_key.into(),
        }
    }

    /// Attach the cross-tenant admin bearer and the `act-as` headers that tell
    /// s10-query which role to evaluate this request as.
    fn prepare(&self, req: reqwest::RequestBuilder, mode: &ActiveMode) -> reqwest::RequestBuilder {
        let mut req = req
            .bearer_auth(&self.admin_key)
            .header("x-s10-act-as", mode.role.as_str());
        if let Some(tenant) = &mode.tenant {
            req = req.header("x-s10-act-as-tenant", tenant);
        }
        req
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let resp = req.send().await.context("request to s10-query failed")?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("s10-query returned {status}: {body}");
        }
        serde_json::from_str(&body).context("parse s10-query response")
    }

    pub async fn admin_query(&self, mode: &ActiveMode, body: Value) -> Result<Value> {
        let req = self
            .http
            .post(format!("{}/v1/admin/query", self.base))
            .json(&body);
        self.send(self.prepare(req, mode)).await
    }

    pub async fn admin_aggregate(&self, mode: &ActiveMode, body: Value) -> Result<Value> {
        let req = self
            .http
            .post(format!("{}/v1/admin/aggregate", self.base))
            .json(&body);
        self.send(self.prepare(req, mode)).await
    }

    pub async fn admin_get_envelope(&self, mode: &ActiveMode, signal_id: &str) -> Result<Value> {
        let mut url = reqwest::Url::parse(&format!("{}/v1/admin/envelope/", self.base))
            .context("bad s10-query base URL")?;
        // Push as one encoded path segment, so `../tenants` stays a signal id.
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("bad s10-query base URL"))?
            .pop_if_empty()
            .push(signal_id);
        let req = self.http.get(url);
        self.send(self.prepare(req, mode)).await
    }

    pub async fn admin_tenants(&self, mode: &ActiveMode) -> Result<Value> {
        let req = self.http.get(format!("{}/v1/admin/tenants", self.base));
        self.send(self.prepare(req, mode)).await
    }

    /// Fetch Azure Monitor console logs correlated to a signal by time window.
    /// Operators must say which tenant; scoped modes use their own.
    pub async fn tenant_logs(
        &self,
        mode: &ActiveMode,
        signal_id: &str,
        window_ms: Option<u64>,
        tenant_id: Option<&str>,
    ) -> Result<Value> {
        let mut query: Vec<(&str, String)> = vec![("signal_id", signal_id.to_string())];
        if let Some(w) = window_ms {
            query.push(("window_ms", w.to_string()));
        }
        if let Some(t) = tenant_id {
            query.push(("tenant_id", t.to_string()));
        }
        // `.query()` encodes the values, so a signal_id like `x&window_ms=…`
        // can't smuggle in extra parameters.
        let req = self
            .http
            .get(format!("{}/v1/logs", self.base))
            .query(&query);
        self.send(self.prepare(req, mode)).await
    }

    /// Returns `Ok` only when s10-query's `/health` responds 2xx.
    pub async fn health(&self) -> Result<()> {
        let resp = self
            .http
            .get(format!("{}/health", self.base))
            .send()
            .await
            .context("s10-query health request failed")?;
        if resp.status().is_success() {
            Ok(())
        } else {
            bail!("s10-query health returned {}", resp.status())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mode::{ActiveMode, Mode};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json as AxumJson, Router};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// Spawn a stub s10-query: echoes the request body and records the
    /// `authorization` + `x-s10-act-as*` headers it saw.
    async fn stub_query() -> (String, Arc<Mutex<Vec<(String, String)>>>) {
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen_cl = seen.clone();
        let app = Router::new()
            .route(
                "/v1/admin/tenants",
                get(move |headers: HeaderMap| {
                    let seen = seen_cl.clone();
                    async move {
                        let mut s = seen.lock().unwrap();
                        for h in ["authorization", "x-s10-act-as", "x-s10-act-as-tenant"] {
                            if let Some(v) = headers.get(h).and_then(|v| v.to_str().ok()) {
                                s.push((h.to_string(), v.to_string()));
                            }
                        }
                        AxumJson(json!({ "tenants": [] }))
                    }
                }),
            )
            .route(
                "/v1/admin/query",
                post(|body: AxumJson<Value>| async move { AxumJson(json!({ "echo": body.0 })) }),
            )
            .route(
                "/v1/admin/envelope/:id",
                get(
                    |axum::extract::Path(id): axum::extract::Path<String>| async move {
                        AxumJson(json!({ "id": id }))
                    },
                ),
            )
            .route(
                "/v1/logs",
                get(
                    |axum::extract::Query(q): axum::extract::Query<
                        std::collections::HashMap<String, String>,
                    >| async move { AxumJson(json!(q)) },
                ),
            )
            .route(
                "/v1/admin/aggregate",
                post(|| async {
                    (
                        StatusCode::BAD_GATEWAY,
                        AxumJson(json!({ "error": "boom" })),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn admin_tenants_sends_bearer_and_act_as_headers() {
        let (base, seen) = stub_query().await;
        let client = S10Client::new(base, "s10_admin_secret");
        let mode = ActiveMode {
            role: Mode::Viewer,
            tenant: Some("rust-blog".into()),
        };
        let value = client.admin_tenants(&mode).await.unwrap();
        assert_eq!(value, json!({ "tenants": [] }));
        let headers = seen.lock().unwrap().clone();
        assert!(headers.contains(&("authorization".into(), "Bearer s10_admin_secret".into())));
        assert!(headers.contains(&("x-s10-act-as".into(), "viewer".into())));
        assert!(headers.contains(&("x-s10-act-as-tenant".into(), "rust-blog".into())));
    }

    #[tokio::test]
    async fn admin_query_forwards_body() {
        let (base, _) = stub_query().await;
        let client = S10Client::new(base, "k");
        let value = client
            .admin_query(&ActiveMode::new(Mode::Operator), json!({ "kind": "bug" }))
            .await
            .unwrap();
        assert_eq!(value["echo"]["kind"], "bug");
    }

    #[tokio::test]
    async fn non_2xx_response_is_an_error_carrying_the_body() {
        let (base, _) = stub_query().await;
        let client = S10Client::new(base, "k");
        let err = client
            .admin_aggregate(
                &ActiveMode::new(Mode::Operator),
                json!({ "group_by": "kind" }),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("502"), "err: {err}");
        assert!(err.contains("boom"), "err: {err}");
    }

    #[tokio::test]
    async fn signal_ids_are_encoded_not_spliced_into_urls() {
        let (base, _) = stub_query().await;
        let client = S10Client::new(base, "k");
        let mode = ActiveMode::new(Mode::Operator);

        // `../tenants` must stay one path segment, not walk to another route.
        let env = client
            .admin_get_envelope(&mode, "../tenants")
            .await
            .unwrap();
        assert_eq!(env["id"], "../tenants");

        // `&` in a signal id must not add a query parameter.
        let logs = client
            .tenant_logs(&mode, "abc&window_ms=1", Some(5), Some("acme"))
            .await
            .unwrap();
        assert_eq!(logs["signal_id"], "abc&window_ms=1");
        assert_eq!(logs["window_ms"], "5");
        assert_eq!(logs["tenant_id"], "acme");
    }

    #[test]
    fn base_url_trailing_slash_is_trimmed() {
        let client = S10Client::new("http://localhost:8080/", "k");
        assert_eq!(client.base, "http://localhost:8080");
    }
}
