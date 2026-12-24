//! The role a call runs as, and the tool set each role gets.
//!
//! MCP 2026-07-28 has no sessions, so the role can't live in one. Instead
//! `switch_mode` hands back a *mode handle* (`viewer@rust-blog`, `operator`)
//! and the client passes it as the `mode` argument on later calls. Handles
//! aren't secret or signed: they can only lower privileges below this
//! server's `max_role`, so making one up gains nothing.

/// A role the MCP server can present. Mirrors `s10_core::auth::Role` but kept
/// local so the MCP crate stays free of the query service's dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Operator,
    TenantAdmin,
    Viewer,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Operator => "operator",
            Mode::TenantAdmin => "tenant_admin",
            Mode::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "operator" => Some(Mode::Operator),
            "tenant_admin" => Some(Mode::TenantAdmin),
            "viewer" => Some(Mode::Viewer),
            _ => None,
        }
    }

    /// Access breadth — a session may switch to an equal or lower rank only.
    pub fn rank(&self) -> u8 {
        match self {
            Mode::Operator => 2,
            Mode::TenantAdmin => 1,
            Mode::Viewer => 0,
        }
    }
}

/// The role + tenant a session is currently acting as. Sent to s10-query on
/// every call as the `X-S10-Act-As` / `X-S10-Act-As-Tenant` headers.
#[derive(Debug, Clone)]
pub struct ActiveMode {
    pub role: Mode,
    pub tenant: Option<String>,
}

impl ActiveMode {
    pub fn new(role: Mode) -> Self {
        Self { role, tenant: None }
    }

    /// The handle a client passes back as `mode`: `role` or `role@tenant`.
    pub fn to_handle(&self) -> String {
        match &self.tenant {
            Some(t) => format!("{}@{t}", self.role.as_str()),
            None => self.role.as_str().to_string(),
        }
    }

    /// Check a requested role/tenant against this server's ceiling. An
    /// operator dropping to a tenant-scoped role must say which tenant.
    pub fn resolve(role: Mode, tenant: Option<String>, max_role: Mode) -> Result<Self, String> {
        if role.rank() > max_role.rank() {
            return Err(format!(
                "cannot act as {}: this server's highest role is {}",
                role.as_str(),
                max_role.as_str()
            ));
        }
        let tenant = tenant
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if role != Mode::Operator && max_role == Mode::Operator && tenant.is_none() {
            return Err(format!(
                "acting as {} needs a tenant, e.g. {}@my-tenant",
                role.as_str(),
                role.as_str()
            ));
        }
        let tenant = if role == Mode::Operator { None } else { tenant };
        Ok(Self { role, tenant })
    }

    /// Parse a mode handle from a tool call's `mode` argument.
    pub fn from_handle(handle: &str, max_role: Mode) -> Result<Self, String> {
        let (role, tenant) = match handle.trim().split_once('@') {
            Some((r, t)) => (r, Some(t.to_string())),
            None => (handle.trim(), None),
        };
        let role = Mode::parse(role).ok_or_else(|| format!("unknown role in mode {handle:?}"))?;
        Self::resolve(role, tenant, max_role)
    }
}

/// The tools each role gets. A session can only list and call the tools for
/// its current mode. That's what makes "switch to viewer" actually limit
/// access.
pub fn tools_for(role: Mode) -> &'static [&'static str] {
    match role {
        // Operators and tenant admins get every tool.
        Mode::Operator | Mode::TenantAdmin => &[
            "switch_mode",
            "list_tenants",
            "query_signals",
            "aggregate_signals",
            "recent_bugs",
            "get_bug_context",
            "get_logs",
        ],
        // A viewer does not choose tenants — `list_tenants` is dropped.
        Mode::Viewer => &[
            "switch_mode",
            "query_signals",
            "aggregate_signals",
            "recent_bugs",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_orders_roles() {
        assert!(Mode::Operator.rank() > Mode::TenantAdmin.rank());
        assert!(Mode::TenantAdmin.rank() > Mode::Viewer.rank());
    }

    #[test]
    fn viewer_tool_set_excludes_list_tenants() {
        assert!(!tools_for(Mode::Viewer).contains(&"list_tenants"));
        assert!(tools_for(Mode::Viewer).contains(&"query_signals"));
        assert!(tools_for(Mode::Viewer).contains(&"switch_mode"));
    }

    #[test]
    fn operator_tool_set_is_full() {
        assert!(tools_for(Mode::Operator).contains(&"list_tenants"));
    }

    #[test]
    fn handles_round_trip_and_never_raise_privileges() {
        let viewer = ActiveMode::from_handle("viewer@rust-blog", Mode::Operator).unwrap();
        assert_eq!(viewer.role, Mode::Viewer);
        assert_eq!(viewer.tenant.as_deref(), Some("rust-blog"));
        assert_eq!(viewer.to_handle(), "viewer@rust-blog");
        assert_eq!(
            ActiveMode::from_handle("operator", Mode::Operator)
                .unwrap()
                .to_handle(),
            "operator"
        );

        // Can't go above the server's ceiling, whatever the handle says.
        assert!(ActiveMode::from_handle("operator", Mode::Viewer).is_err());
        assert!(ActiveMode::from_handle("tenant_admin@x", Mode::Viewer).is_err());
        // An operator dropping down must name a tenant.
        assert!(ActiveMode::from_handle("viewer", Mode::Operator).is_err());
        assert!(ActiveMode::from_handle("viewer@", Mode::Operator).is_err());
        // A tenant-scoped server needs no tenant (s10-query pins it).
        assert!(ActiveMode::from_handle("viewer", Mode::TenantAdmin).is_ok());
        assert!(ActiveMode::from_handle("root", Mode::Operator).is_err());
    }

    #[test]
    fn parse_roundtrips() {
        for m in [Mode::Operator, Mode::TenantAdmin, Mode::Viewer] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("root"), None);
    }
}
