//! The active role a session is operating as, and the tool set each role gets.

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
    fn parse_roundtrips() {
        for m in [Mode::Operator, Mode::TenantAdmin, Mode::Viewer] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("root"), None);
    }
}
