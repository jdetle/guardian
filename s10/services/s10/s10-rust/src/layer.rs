//! `S10Layer`: axum/Tower middleware that sends one span envelope per HTTP
//! request.
//!
//! /v1/metrics/aggregate and the console /perf page rely on this exact shape:
//! - `name` is always `"http.server.request"`. Never use per-route names.
//! - The route, with ids replaced, goes in `attributes."http.route"`.
//! - The method goes in `"http.method"` and the status code in
//!   `"http.status_code"` (as a string).
//! - Span status is `error` for 5xx responses and only then.
//! - Duration is `span.end_time - span.start_time`, in epoch milliseconds.
//!
//! Health checks, probes and CORS preflight requests send nothing.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::SystemTime;

use axum::http::{Method, Request, Response};
use tower::{Layer, Service};

use crate::builder::EnvelopeBuilder;
use crate::client::S10Client;
use s10_schema::envelope::{SignalKind, SpanStatus};

/// The constant span name for HTTP server spans.
pub const HTTP_SERVER_SPAN: &str = "http.server.request";

/// Paths that never send spans. Probes hit them all the time, and on a quiet
/// app that noise would drown out real traffic (and cost money).
const EXCLUDED_PATHS: &[&str] = &["/health", "/healthz", "/ready", "/readyz", "/info"];

#[derive(Clone)]
pub struct S10Layer {
    client: S10Client,
}

impl S10Layer {
    pub fn new(client: S10Client) -> Self {
        Self { client }
    }
}

impl<S> Layer<S> for S10Layer {
    type Service = S10Service<S>;

    fn layer(&self, inner: S) -> Self::Service {
        S10Service {
            inner,
            client: self.client.clone(),
        }
    }
}

#[derive(Clone)]
pub struct S10Service<S> {
    inner: S,
    client: S10Client,
}

impl<S, ReqBody, ResBody> Service<Request<ReqBody>> for S10Service<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    ReqBody: Send + 'static,
    ResBody: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        let method = req.method().clone();
        let path = req.uri().path().to_string();
        let client = self.client.clone();
        let mut inner = self.inner.clone();

        Box::pin(async move {
            let skip = method == Method::OPTIONS || EXCLUDED_PATHS.contains(&path.as_str());
            let start = now_ms();

            let response = inner.call(req).await?;

            if skip {
                return Ok(response);
            }
            let end = now_ms();
            let status = response.status();

            EnvelopeBuilder::new(SignalKind::Span)
                .name(HTTP_SERVER_SPAN)
                .attr("http.method", serde_json::json!(method.as_str()))
                .attr("http.route", serde_json::json!(normalize_route(&path)))
                .attr(
                    "http.status_code",
                    serde_json::json!(status.as_u16().to_string()),
                )
                .span_times(start, end)
                .span_status(if status.is_server_error() {
                    SpanStatus::Error
                } else {
                    SpanStatus::Ok
                })
                .send(&client)
                .await;

            Ok(response)
        })
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Replace id-looking path segments with `:id`, so `http.route` only has a
/// small set of values. Otherwise ingest's limit on distinct values would
/// start rejecting it once enough unique paths piled up.
pub fn normalize_route(path: &str) -> String {
    let normalized = path
        .split('/')
        .map(|seg| if looks_like_id(seg) { ":id" } else { seg })
        .collect::<Vec<_>>()
        .join("/");
    if normalized.is_empty() {
        "/".to_string()
    } else {
        normalized
    }
}

/// Does this path segment look like an id? Same rules as the rbac module in
/// s10-core: numbers, uuids, long hex, ulids, or long mixed tokens.
fn looks_like_id(seg: &str) -> bool {
    if seg.len() < 2 {
        return false;
    }
    let digits = seg.chars().filter(|c| c.is_ascii_digit()).count();
    if digits == seg.len() {
        return true;
    }
    if seg.len() == 36
        && seg.split('-').count() == 5
        && seg.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return true;
    }
    if seg.len() >= 16 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    if seg.len() == 26 && digits > 0 && seg.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    if seg.len() >= 12
        && digits > 0
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::normalize_route;

    #[test]
    fn routes_template_identifier_segments() {
        assert_eq!(normalize_route("/users/12345/posts"), "/users/:id/posts");
        assert_eq!(
            normalize_route("/t/550e8400-e29b-41d4-a716-446655440000"),
            "/t/:id"
        );
        assert_eq!(
            normalize_route("/sig/01HZX3V9K8ABCDEFGHJKMNPQR2"),
            "/sig/:id"
        );
    }

    #[test]
    fn routes_keep_normal_segments() {
        assert_eq!(
            normalize_route("/analytics/top-posts"),
            "/analytics/top-posts"
        );
        assert_eq!(normalize_route("/"), "/");
        assert_eq!(normalize_route(""), "/");
        assert_eq!(normalize_route("/v1/info"), "/v1/info");
    }
}
