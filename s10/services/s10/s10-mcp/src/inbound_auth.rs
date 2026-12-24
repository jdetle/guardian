//! Who may call `/mcp`.
//!
//! s10-mcp holds an operator key for s10-query, so anyone who can reach
//! `/mcp` can read every tenant's data. Set `S10_MCP_INBOUND_KEYS` and callers
//! must send one of those keys, either as `Authorization: Bearer <key>` or as
//! `x-api-key: <key>`. On AWS the caller is the AgentCore Gateway, which gets
//! the key from AgentCore Identity and sends it as `x-api-key`.
//!
//! With no keys configured the endpoint stays open, as it was before. That's
//! only safe behind something else that authenticates (the Azure deploy sits
//! behind Cloudflare Access), so startup logs a warning.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header::AUTHORIZATION, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use subtle::ConstantTimeEq;

/// The accepted bearer keys. Empty means "no check".
#[derive(Clone, Default)]
pub struct InboundKeys(Arc<Vec<String>>);

impl InboundKeys {
    pub fn new(keys: Vec<String>) -> Self {
        Self(Arc::new(keys))
    }

    pub fn is_enabled(&self) -> bool {
        !self.0.is_empty()
    }

    /// True if `token` is one of the keys. Every key is compared in constant
    /// time, so response timing doesn't reveal how close a guess was.
    pub fn accepts(&self, token: &str) -> bool {
        self.0.iter().fold(false, |hit, key| {
            hit | bool::from(key.as_bytes().ct_eq(token.as_bytes()))
        })
    }
}

/// The header AgentCore Gateway is configured to send the key in.
pub const API_KEY_HEADER: &str = "x-api-key";

/// Axum middleware: 401 unless the request carries an accepted key.
pub async fn require_key(State(keys): State<InboundKeys>, req: Request, next: Next) -> Response {
    if !keys.is_enabled() {
        return next.run(req).await;
    }
    let headers = req.headers();
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim);
    let api_key = headers
        .get(API_KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let ok = bearer.is_some_and(|t| keys.accepts(t)) || api_key.is_some_and(|t| keys.accepts(t));
    match ok {
        true => next.run(req).await,
        _ => (
            StatusCode::UNAUTHORIZED,
            [("www-authenticate", "Bearer")],
            "unauthorized",
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware::from_fn_with_state;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    fn app(keys: InboundKeys) -> Router {
        Router::new()
            .route("/mcp", post(|| async { "tools" }))
            .layer(from_fn_with_state(keys, require_key))
    }

    async fn status(keys: InboundKeys, auth: Option<&str>) -> StatusCode {
        let mut req = Request::post("/mcp");
        if let Some(a) = auth {
            req = req.header(AUTHORIZATION, a);
        }
        app(keys)
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn with_keys_only_a_matching_bearer_gets_in() {
        let keys = InboundKeys::new(vec!["k1".into(), "k2".into()]);
        assert_eq!(
            status(keys.clone(), Some("Bearer k2")).await,
            StatusCode::OK
        );
        assert_eq!(
            status(keys.clone(), Some("bearer k1")).await,
            StatusCode::OK
        );
        for bad in [
            None,
            Some("Bearer"),
            Some("Bearer k"),
            Some("Bearer k22"),
            Some("Basic k1"),
            Some("k1"),
        ] {
            assert_eq!(
                status(keys.clone(), bad).await,
                StatusCode::UNAUTHORIZED,
                "{bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_gateway_style_x_api_key_header_works_too() {
        let keys = InboundKeys::new(vec!["k1".into()]);
        let call = |v: &'static str| {
            let req = Request::post("/mcp")
                .header(API_KEY_HEADER, v)
                .body(Body::empty())
                .unwrap();
            app(keys.clone()).oneshot(req)
        };
        assert_eq!(call("k1").await.unwrap().status(), StatusCode::OK);
        assert_eq!(call("k2").await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn without_keys_the_endpoint_is_open_as_before() {
        assert_eq!(status(InboundKeys::default(), None).await, StatusCode::OK);
    }

    #[test]
    fn accepts_is_exact() {
        let keys = InboundKeys::new(vec!["secret".into()]);
        assert!(keys.accepts("secret"));
        assert!(!keys.accepts("secre"));
        assert!(!keys.accepts("secrets"));
        assert!(!keys.accepts(""));
    }
}
