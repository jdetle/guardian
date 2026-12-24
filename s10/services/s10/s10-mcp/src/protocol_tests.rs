//! End-to-end checks that s10-mcp speaks MCP 2026-07-28 (stateless) over
//! HTTP, while still serving older clients. These drive the real router with
//! raw JSON-RPC, against a stub s10-query that records what it was asked.

use std::sync::{Arc, Mutex};

use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::client::S10Client;
use crate::config::McpConfig;
use crate::mode::Mode;

const V_NEW: &str = "2026-07-28";
const V_OLD: &str = "2025-11-25";
const KEY: &str = "gateway-key";

/// What the stub s10-query saw: (path, x-s10-act-as, x-s10-act-as-tenant).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

async fn stub_query() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let record = |path: &'static str, seen: Seen| {
        move |headers: HeaderMap| {
            let seen = seen.clone();
            async move {
                let h = |n: &str| {
                    headers
                        .get(n)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string()
                };
                seen.lock().unwrap().push((
                    path.into(),
                    h("x-s10-act-as"),
                    h("x-s10-act-as-tenant"),
                ));
                Json(json!({ "rows": [], "tenants": [] }))
            }
        }
    };
    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/admin/query", post(record("query", seen.clone())))
        .route("/v1/admin/tenants", get(record("tenants", seen.clone())));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

struct Mcp {
    url: String,
    http: reqwest::Client,
    seen: Seen,
}

async fn spawn(stateless: bool) -> Mcp {
    let (query_url, seen) = stub_query().await;
    let cfg = McpConfig {
        query_url: query_url.clone(),
        admin_key: "admin".into(),
        host: "127.0.0.1".into(),
        port: 0,
        allowed_hosts: vec!["127.0.0.1".into()],
        max_role: Mode::Operator,
        inbound_keys: vec![KEY.into()],
        stateless,
    };
    let app = crate::router(&cfg, Arc::new(S10Client::new(query_url, "admin")));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Mcp {
        url: format!("http://{addr}/mcp"),
        http: reqwest::Client::new(),
        seen,
    }
}

/// `_meta` every 2026-07-28 request carries in place of `initialize`.
fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": V_NEW,
        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

impl Mcp {
    /// One stateless 2026-07-28 request. Returns (status, headers, body).
    async fn call(
        &self,
        id: u64,
        method: &str,
        name: Option<&str>,
        mut params: Value,
    ) -> (u16, HeaderMap, Value) {
        params["_meta"] = meta();
        let mut req = self
            .http
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", V_NEW)
            .header("Mcp-Method", method)
            .header("x-api-key", KEY)
            .json(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        if let Some(n) = name {
            req = req.header("Mcp-Name", n);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let text = resp.text().await.unwrap();
        (status, headers, parse_body(&text))
    }

    async fn call_tool(&self, tool: &str, args: Value) -> Value {
        let (status, _, body) = self
            .call(
                7,
                "tools/call",
                Some(tool),
                json!({ "name": tool, "arguments": args }),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        body
    }
}

/// The body is plain JSON, or a single SSE `data:` event.
fn parse_body(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| {
        let data = text
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(str::trim)
            .find(|d| !d.is_empty())
            .unwrap_or("null");
        serde_json::from_str(data).unwrap_or(Value::Null)
    })
}

#[tokio::test]
async fn discover_advertises_2026_07_28_without_a_session() {
    let mcp = spawn(false).await;
    let (status, headers, body) = mcp.call(1, "server/discover", None, json!({})).await;
    assert_eq!(status, 200, "{body}");
    let versions = body["result"]["supportedVersions"].as_array().unwrap();
    assert!(versions.iter().any(|v| v == V_NEW), "{body}");
    assert!(
        versions.iter().any(|v| v == V_OLD),
        "older clients still supported: {body}"
    );
    assert_eq!(
        body["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "s10-mcp"
    );
    assert!(body["result"]["capabilities"]["tools"].is_object());
    assert!(
        headers.get("mcp-session-id").is_none(),
        "2026-07-28 has no sessions"
    );
}

#[tokio::test]
async fn tools_list_works_cold_and_is_cacheable_and_stable() {
    let mcp = spawn(false).await;
    // No initialize first: 2026-07-28 requests stand alone.
    let (status, headers, body) = mcp.call(1, "tools/list", None, json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert!(headers.get("mcp-session-id").is_none());
    let result = &body["result"];
    assert_eq!(result["resultType"], "complete");
    assert!(result["ttlMs"].as_u64().unwrap() > 0, "{result}");
    assert_eq!(result["cacheScope"], "public");
    let names: Vec<&str> = result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "deterministic order");
    assert!(names.contains(&"query_signals"));

    // Same answer every time; nothing per-connection.
    let (_, _, again) = mcp.call(2, "tools/list", None, json!({})).await;
    assert_eq!(again["result"]["tools"], result["tools"]);
}

#[tokio::test]
async fn every_tool_advertises_the_mode_argument() {
    let mcp = spawn(false).await;
    let (_, _, body) = mcp.call(1, "tools/list", None, json!({})).await;
    for tool in body["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        if name == "switch_mode" {
            continue;
        }
        assert!(
            tool["inputSchema"]["properties"]["mode"].is_object(),
            "{name} has no `mode` argument"
        );
    }
}

#[tokio::test]
async fn mode_handles_carry_the_role_between_stateless_calls() {
    let mcp = spawn(false).await;

    // switch_mode hands back a handle instead of storing anything.
    let body = mcp
        .call_tool("switch_mode", json!({ "role": "viewer", "tenant": "acme" }))
        .await;
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    let handle = serde_json::from_str::<Value>(text).unwrap()["mode"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(handle, "viewer@acme");

    // A later, separate request runs as that role because it passes the handle.
    mcp.call_tool("query_signals", json!({ "mode": handle, "kind": "bug" }))
        .await;
    // Without a handle it runs at the server's default role.
    mcp.call_tool("query_signals", json!({ "kind": "bug" }))
        .await;

    let seen = mcp.seen.lock().unwrap().clone();
    assert_eq!(seen[0], ("query".into(), "viewer".into(), "acme".into()));
    assert_eq!(seen[1], ("query".into(), "operator".into(), "".into()));
}

#[tokio::test]
async fn a_handle_can_not_raise_privileges_or_unlock_tools() {
    let mcp = spawn(false).await;
    // Viewers don't get list_tenants, whatever they ask for.
    let body = mcp
        .call_tool("list_tenants", json!({ "mode": "viewer@acme" }))
        .await;
    assert!(body["error"].is_object(), "{body}");
    // An operator dropping to viewer must name a tenant.
    let body = mcp
        .call_tool("query_signals", json!({ "mode": "viewer" }))
        .await;
    assert!(body["error"].is_object(), "{body}");
    assert!(
        mcp.seen.lock().unwrap().is_empty(),
        "nothing reached s10-query"
    );
}

#[tokio::test]
async fn requests_without_the_key_are_refused() {
    let mcp = spawn(false).await;
    let resp = mcp
        .http
        .post(&mcp.url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", V_NEW)
        .header("Mcp-Method", "tools/list")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta() } }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
}

#[tokio::test]
async fn older_clients_still_get_a_session_unless_stateless_is_forced() {
    async fn initialize(mcp: &Mcp) -> reqwest::Response {
        mcp.http
            .post(&mcp.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("x-api-key", KEY)
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": V_OLD,
                    "capabilities": {},
                    "clientInfo": { "name": "old", "version": "1" }
                }
            }))
            .send()
            .await
            .unwrap()
    }
    let legacy = spawn(false).await;
    let resp = initialize(&legacy).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(resp.headers().get("mcp-session-id").is_some());

    let forced = spawn(true).await;
    let resp = initialize(&forced).await;
    assert!(resp.headers().get("mcp-session-id").is_none());
}
