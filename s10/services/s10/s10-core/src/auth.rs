use std::collections::{HashMap, HashSet};

use axum::http::{header::AUTHORIZATION, HeaderMap};
use subtle::ConstantTimeEq;

use crate::config::S10Config;

/// Pull the token out of an `Authorization: Bearer <token>` header.
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?;
    raw.strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .map(str::trim)
}

/// Compare two secrets without leaking how many leading bytes matched.
/// Plain `==` stops at the first wrong byte, which lets an attacker guess a
/// key one byte at a time by timing the responses.
fn secret_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// Find the tenant that owns `token` in a `tenant -> key` map.
/// Checks every key, so the time taken doesn't depend on which one matched.
pub fn tenant_for_key<'a>(token: &str, keys: &'a HashMap<String, String>) -> Option<&'a str> {
    let mut found = None;
    for (tenant, key) in keys {
        if secret_eq(key, token) && found.is_none() {
            found = Some(tenant.as_str());
        }
    }
    found
}

/// True if `token` is one of `keys`, compared in constant time.
fn key_in_set(token: &str, keys: &HashSet<String>) -> bool {
    keys.iter()
        .fold(false, |hit, key| hit | secret_eq(key, token))
}

/// Check the bearer token against a `tenant -> key` map (ingest keys or
/// query keys). Returns the tenant on success.
pub fn authenticate_tenant_key<'a>(
    headers: &HeaderMap,
    keys: &'a HashMap<String, String>,
) -> Option<&'a str> {
    tenant_for_key(bearer_token(headers)?, keys)
}

/// True if the bearer token is an admin key. Admin keys aren't tied to a
/// tenant: whoever holds one can read every tenant's data.
pub fn authenticate_admin(headers: &HeaderMap, keys: &HashSet<String>) -> bool {
    bearer_token(headers).is_some_and(|token| key_in_set(token, keys))
}

/// RBAC roles, ordered loosely by breadth of access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Cross-tenant platform operator. Sees every tenant, full detail.
    Operator,
    /// Admin within a single tenant. Sees that tenant's data, full detail.
    TenantAdmin,
    /// Member of a tenant. Sees their own signals in full and their
    /// coworkers' signals as anonymized, envelope-free telemetry.
    Viewer,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Operator => "operator",
            Role::TenantAdmin => "tenant_admin",
            Role::Viewer => "viewer",
        }
    }

    /// Access breadth, used to enforce downgrade-only `act-as`.
    pub fn rank(&self) -> u8 {
        match self {
            Role::Operator => 2,
            Role::TenantAdmin => 1,
            Role::Viewer => 0,
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s.trim() {
            "operator" => Some(Role::Operator),
            "tenant_admin" => Some(Role::TenantAdmin),
            "viewer" => Some(Role::Viewer),
            _ => None,
        }
    }
}

/// Header naming the role a caller wants to be evaluated as. Honored only as a
/// downgrade — see [`apply_act_as`].
pub const ACT_AS_HEADER: &str = "x-s10-act-as";
/// Header naming the tenant an operator is scoping down to.
pub const ACT_AS_TENANT_HEADER: &str = "x-s10-act-as-tenant";

/// Why an `act-as` override was rejected.
#[derive(Debug, Clone)]
pub enum ActAsError {
    /// The `X-S10-Act-As` value is not a known role.
    UnknownRole(String),
    /// The caller asked for a role broader than their key grants.
    Escalation { from: Role, to: Role },
    /// An operator must name a tenant to scope down to.
    TenantRequired,
}

/// Who is calling, worked out from their bearer token. Every access check
/// runs against this.
#[derive(Debug, Clone)]
pub struct Principal {
    pub role: Role,
    /// `None` for [`Role::Operator`] (all tenants); `Some` otherwise.
    pub tenant: Option<String>,
    /// The `identity.distinct_id` this principal owns. Set for viewers so the
    /// service can tell a viewer's own signals from their coworkers'.
    pub subject: Option<String>,
}

/// Work out who is calling from their bearer token:
/// - an admin key makes you an operator (every tenant),
/// - a per-tenant query key makes you that tenant's admin,
/// - an RBAC key gives you whatever role it was issued with.
pub fn authenticate(headers: &HeaderMap, config: &S10Config) -> Option<Principal> {
    let token = bearer_token(headers)?;

    if key_in_set(token, &config.admin_keys) {
        return Some(Principal {
            role: Role::Operator,
            tenant: None,
            subject: None,
        });
    }

    if let Some(tenant) = tenant_for_key(token, &config.query_keys) {
        return Some(Principal {
            role: Role::TenantAdmin,
            tenant: Some(tenant.to_string()),
            subject: None,
        });
    }

    let entry = config.rbac_keys.iter().fold(None, |found, e| {
        found.or(secret_eq(&e.key, token).then_some(e))
    })?;
    let role = match entry.role.as_str() {
        "viewer" => Role::Viewer,
        "tenant_admin" => Role::TenantAdmin,
        // An RBAC key can never grant operator, and a typo'd role gets nothing.
        _ => return None,
    };
    Some(Principal {
        role,
        tenant: Some(entry.tenant.clone()),
        subject: entry.subject.clone(),
    })
}

/// Apply an optional `act-as` override to an authenticated principal.
///
/// The override can **only lower** access. You can act as the same role or a
/// lesser one, never a greater one. This lets an operator see exactly what a
/// viewer sees without making a viewer key. The key itself is still the real
/// limit on access.
///
/// An operator dropping to a tenant-scoped role must name the tenant via
/// [`ACT_AS_TENANT_HEADER`]. The override always sets `subject: None`, so
/// "viewer mode" is a generic viewer: none of the signals count as the
/// caller's own, and every envelope comes back anonymized.
pub fn apply_act_as(headers: &HeaderMap, principal: Principal) -> Result<Principal, ActAsError> {
    let Some(raw) = headers.get(ACT_AS_HEADER).and_then(|v| v.to_str().ok()) else {
        return Ok(principal);
    };
    let target = Role::parse(raw).ok_or_else(|| ActAsError::UnknownRole(raw.trim().to_string()))?;

    if target == principal.role {
        return Ok(principal);
    }
    if target.rank() > principal.role.rank() {
        return Err(ActAsError::Escalation {
            from: principal.role,
            to: target,
        });
    }

    // Strict downgrade. A tenant-scoped principal stays on its own tenant; an
    // operator must name the tenant it is scoping down into.
    let tenant = match principal.tenant.clone() {
        Some(tenant) => Some(tenant),
        None => {
            let tenant = headers
                .get(ACT_AS_TENANT_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or(ActAsError::TenantRequired)?;
            Some(tenant.to_string())
        }
    };

    Ok(Principal {
        role: target,
        tenant,
        subject: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers_with(auth: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, HeaderValue::from_str(auth).unwrap());
        h
    }

    fn admin_set() -> HashSet<String> {
        ["s10_admin_secret".to_string()].into_iter().collect()
    }

    #[test]
    fn authenticate_admin_accepts_configured_key() {
        assert!(authenticate_admin(
            &headers_with("Bearer s10_admin_secret"),
            &admin_set()
        ));
    }

    #[test]
    fn authenticate_admin_rejects_wrong_key() {
        assert!(!authenticate_admin(
            &headers_with("Bearer wrong"),
            &admin_set()
        ));
    }

    #[test]
    fn authenticate_admin_rejects_missing_header() {
        assert!(!authenticate_admin(&HeaderMap::new(), &admin_set()));
    }

    #[test]
    fn authenticate_admin_rejects_when_no_keys_configured() {
        assert!(!authenticate_admin(
            &headers_with("Bearer s10_admin_secret"),
            &HashSet::new()
        ));
    }

    fn config_with_keys() -> S10Config {
        S10Config {
            admin_keys: admin_set(),
            query_keys: [("acme".to_string(), "s10_query_acme".to_string())].into(),
            rbac_keys: vec![
                crate::config::RbacKeyEntry {
                    key: "s10_rbac_viewer".into(),
                    tenant: "acme".into(),
                    role: "viewer".into(),
                    subject: Some("u42".into()),
                },
                crate::config::RbacKeyEntry {
                    key: "s10_rbac_bad_role".into(),
                    tenant: "acme".into(),
                    role: "operator".into(),
                    subject: None,
                },
            ],
            ..S10Config::default()
        }
    }

    #[test]
    fn admin_key_resolves_to_operator_with_no_tenant() {
        let p = authenticate(
            &headers_with("Bearer s10_admin_secret"),
            &config_with_keys(),
        )
        .unwrap();
        assert_eq!(p.role, Role::Operator);
        assert_eq!(p.tenant, None);
    }

    #[test]
    fn query_key_resolves_to_tenant_admin_of_its_tenant() {
        let p = authenticate(&headers_with("Bearer s10_query_acme"), &config_with_keys()).unwrap();
        assert_eq!(p.role, Role::TenantAdmin);
        assert_eq!(p.tenant.as_deref(), Some("acme"));
    }

    #[test]
    fn rbac_viewer_key_carries_its_subject() {
        let p = authenticate(&headers_with("Bearer s10_rbac_viewer"), &config_with_keys()).unwrap();
        assert_eq!(p.role, Role::Viewer);
        assert_eq!(p.tenant.as_deref(), Some("acme"));
        assert_eq!(p.subject.as_deref(), Some("u42"));
    }

    #[test]
    fn rbac_key_can_never_grant_operator() {
        assert!(authenticate(
            &headers_with("Bearer s10_rbac_bad_role"),
            &config_with_keys()
        )
        .is_none());
    }

    #[test]
    fn unknown_or_missing_token_is_rejected() {
        let config = config_with_keys();
        assert!(authenticate(&headers_with("Bearer nope"), &config).is_none());
        assert!(authenticate(&headers_with("Basic s10_admin_secret"), &config).is_none());
        assert!(authenticate(&HeaderMap::new(), &config).is_none());
    }

    #[test]
    fn a_prefix_of_a_key_does_not_match() {
        let config = config_with_keys();
        assert!(authenticate(&headers_with("Bearer s10_query_acm"), &config).is_none());
        assert!(authenticate(&headers_with("Bearer s10_query_acmee"), &config).is_none());
    }

    #[test]
    fn role_names_round_trip() {
        for role in [Role::Operator, Role::TenantAdmin, Role::Viewer] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::TenantAdmin.as_str(), "tenant_admin");
        assert_eq!(Role::parse(" viewer "), Some(Role::Viewer));
        assert_eq!(Role::parse("admin"), None);
    }

    #[test]
    fn rbac_tenant_admin_key_resolves_to_tenant_admin() {
        let mut config = config_with_keys();
        config.rbac_keys.push(crate::config::RbacKeyEntry {
            key: "s10_rbac_admin".into(),
            tenant: "acme".into(),
            role: "tenant_admin".into(),
            subject: None,
        });
        let p = authenticate(&headers_with("Bearer s10_rbac_admin"), &config).unwrap();
        assert_eq!(p.role, Role::TenantAdmin);
        assert_eq!(p.tenant.as_deref(), Some("acme"));
    }

    #[test]
    fn tenant_for_key_finds_the_owner() {
        let keys: HashMap<String, String> = [
            ("a".to_string(), "key-a".to_string()),
            ("b".to_string(), "key-b".to_string()),
        ]
        .into();
        assert_eq!(tenant_for_key("key-b", &keys), Some("b"));
        assert_eq!(tenant_for_key("key-c", &keys), None);
        assert_eq!(tenant_for_key("", &keys), None);
    }

    #[test]
    fn lowercase_bearer_prefix_is_accepted_and_whitespace_trimmed() {
        let keys: HashMap<String, String> = [("a".to_string(), "key-a".to_string())].into();
        assert_eq!(
            authenticate_tenant_key(&headers_with("bearer  key-a "), &keys),
            Some("a")
        );
    }

    fn act_as_headers(role: &str, tenant: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(ACT_AS_HEADER, HeaderValue::from_str(role).unwrap());
        if let Some(t) = tenant {
            h.insert(ACT_AS_TENANT_HEADER, HeaderValue::from_str(t).unwrap());
        }
        h
    }

    fn operator() -> Principal {
        Principal {
            role: Role::Operator,
            tenant: None,
            subject: None,
        }
    }

    #[test]
    fn act_as_absent_returns_principal_unchanged() {
        let out = apply_act_as(&HeaderMap::new(), operator()).unwrap();
        assert_eq!(out.role, Role::Operator);
    }

    #[test]
    fn operator_can_act_as_viewer_with_tenant() {
        let out = apply_act_as(&act_as_headers("viewer", Some("rust-blog")), operator()).unwrap();
        assert_eq!(out.role, Role::Viewer);
        assert_eq!(out.tenant.as_deref(), Some("rust-blog"));
        assert_eq!(out.subject, None, "act-as viewer is a generic viewer");
    }

    #[test]
    fn operator_acting_as_viewer_without_tenant_is_rejected() {
        let err = apply_act_as(&act_as_headers("viewer", None), operator()).unwrap_err();
        assert!(matches!(err, ActAsError::TenantRequired));
    }

    #[test]
    fn tenant_admin_acting_as_viewer_keeps_their_tenant() {
        let principal = Principal {
            role: Role::TenantAdmin,
            tenant: Some("rust-blog".into()),
            subject: None,
        };
        let out = apply_act_as(&act_as_headers("viewer", None), principal).unwrap();
        assert_eq!(out.role, Role::Viewer);
        assert_eq!(out.tenant.as_deref(), Some("rust-blog"));
    }

    #[test]
    fn escalation_is_rejected() {
        let viewer = Principal {
            role: Role::Viewer,
            tenant: Some("rust-blog".into()),
            subject: Some("u42".into()),
        };
        let err = apply_act_as(&act_as_headers("operator", None), viewer).unwrap_err();
        assert!(matches!(err, ActAsError::Escalation { .. }));
    }

    #[test]
    fn unknown_act_as_role_is_rejected() {
        let err = apply_act_as(&act_as_headers("superuser", None), operator()).unwrap_err();
        assert!(matches!(err, ActAsError::UnknownRole(_)));
    }
}
