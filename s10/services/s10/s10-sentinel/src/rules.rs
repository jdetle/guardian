//! Alert rule loading + validation.
//!
//! Rules live in the repo. `services/s10/alerts/rules.yaml` is built in and
//! used by default. `S10_ALERT_RULES_PATH` can point at another file (same
//! idea as the scrub rules). Every rule needs a unique id and a non-empty
//! `runbook_url`. The unit test below checks the built-in file in CI.

use serde::Deserialize;
use std::path::Path;

pub const DEFAULT_RULES_YAML: &str = include_str!("../../alerts/rules.yaml");

#[derive(Debug, Deserialize)]
struct RulesFile {
    #[serde(default)]
    version: u32,
    rules: Vec<Rule>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub id: String,
    pub title: String,
    #[serde(default = "default_severity")]
    pub severity: String,
    pub runbook_url: String,
    /// Who owns the rule. Only for people reading rules.yaml; unused at runtime.
    #[serde(default)]
    #[allow(dead_code)]
    pub owner: String,
    /// Tenant the rule evaluates against (`_platform` for platform-wide).
    pub tenant_id: String,
    pub source: Source,
    pub comparison: Comparison,
    pub threshold: f64,
    #[serde(default = "default_window")]
    pub window_minutes: i64,
    /// While firing, re-send notifications at most this often.
    #[serde(default = "default_renotify")]
    pub renotify_minutes: i64,
}

fn default_severity() -> String {
    "warning".to_string()
}
fn default_window() -> i64 {
    60
}
fn default_renotify() -> i64 {
    240
}

/// What a rule measures. Every variant maps onto a Postgres query the store
/// already serves, so rules never contain SQL.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    /// Count of matching envelopes in the window.
    Timeseries {
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Total LLM spend (USD) in the window — ai.usage + ai.generation.
    LlmCost {},
    /// Alert on a single operation's rolling spend, bounded by the customer's ceiling.
    AdaptiveLlmCost {
        operation: String,
        floor_usd: f64,
        factor: f64,
    },
    /// Failure fraction of terminal generations per service, operation and release.
    AiReleaseFailureRate { min_attempts: i64 },
    /// A /v1/metrics/aggregate statistic for one envelope name.
    Metric {
        #[serde(default)]
        kind: Option<String>,
        name: String,
        /// `span_duration_ms` (default) | `measurements.<key>`
        #[serde(default)]
        value: Option<String>,
        stat: Stat,
    },
    /// Minutes since the newest matching envelope. Used to notice when
    /// something goes quiet. If nothing was ever seen, the age is huge, so the
    /// rule fires. That's on purpose.
    Absence {
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Mean of `measurements.ok` for one uptime check (1.0 = fully up).
    /// No data counts as 1.0. A separate absence rule catches checks that
    /// stopped reporting.
    Uptime { check: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stat {
    P50,
    P95,
    P99,
    Avg,
    Count,
    ErrorRate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Gt,
    Gte,
    Lt,
    Lte,
}

impl Comparison {
    pub fn breached(self, value: f64, threshold: f64) -> bool {
        match self {
            Comparison::Gt => value > threshold,
            Comparison::Gte => value >= threshold,
            Comparison::Lt => value < threshold,
            Comparison::Lte => value <= threshold,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Comparison::Gt => "gt",
            Comparison::Gte => "gte",
            Comparison::Lt => "lt",
            Comparison::Lte => "lte",
        }
    }
}

/// Load rules from `S10_ALERT_RULES_PATH` or the baked-in default. A broken
/// override falls back to the baked-in set (never to zero rules silently).
pub fn load_rules() -> Vec<Rule> {
    let yaml = match std::env::var("S10_ALERT_RULES_PATH") {
        Ok(path) if !path.is_empty() => match std::fs::read_to_string(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(path = %path, error = %e, "failed to read S10_ALERT_RULES_PATH; falling back to baked-in rules");
                DEFAULT_RULES_YAML.to_string()
            }
        },
        _ => DEFAULT_RULES_YAML.to_string(),
    };
    parse_or_default(&yaml)
}

/// Parse `yaml`, or fall back to the baked-in rules if it's broken. A typo in
/// the override must not switch off alerting (the dead-man rule included).
fn parse_or_default(yaml: &str) -> Vec<Rule> {
    parse_rules(yaml).unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to parse alert rules; using the baked-in rules");
        parse_rules(DEFAULT_RULES_YAML).unwrap_or_default()
    })
}

pub fn parse_rules(yaml: &str) -> anyhow::Result<Vec<Rule>> {
    let parsed: RulesFile = serde_yaml::from_str(yaml)?;
    if parsed.version != 1 {
        anyhow::bail!("unsupported alert-rules version: {}", parsed.version);
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in &parsed.rules {
        if r.id.trim().is_empty() {
            anyhow::bail!("rule with empty id");
        }
        if !seen.insert(r.id.clone()) {
            anyhow::bail!("duplicate rule id: {}", r.id);
        }
        if r.title.trim().is_empty() {
            anyhow::bail!("rule {} has no title", r.id);
        }
        // Every rule must have a runbook.
        if r.runbook_url.trim().is_empty() {
            anyhow::bail!("rule {} has no runbook_url", r.id);
        }
        if r.tenant_id.trim().is_empty() {
            anyhow::bail!("rule {} has no tenant_id", r.id);
        }
        if !(1..=10_080).contains(&r.window_minutes) {
            anyhow::bail!("rule {} window_minutes out of range (1..=10080)", r.id);
        }
        if let Source::AdaptiveLlmCost {
            operation,
            floor_usd,
            factor,
        } = &r.source
        {
            if operation.trim().is_empty()
                || operation.trim() != operation
                || !factor.is_finite()
                || *factor <= 1.0
                || !r.threshold.is_finite()
                || !floor_usd.is_finite()
                || *floor_usd <= 0.0
                || *floor_usd > r.threshold
                || !matches!(r.comparison, Comparison::Gt | Comparison::Gte)
            {
                anyhow::bail!("rule {} needs an operation, factor > 1, 0 < floor_usd <= threshold and gt or gte", r.id);
            }
        }
        if let Source::AiReleaseFailureRate { min_attempts } = r.source {
            if min_attempts <= 0
                || !(0.0..=1.0).contains(&r.threshold)
                || !matches!(r.comparison, Comparison::Gt | Comparison::Gte)
            {
                anyhow::bail!("rule {} requires positive min_attempts, a rate threshold in 0..=1, and gt or gte", r.id);
            }
        }
    }
    Ok(parsed.rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_override_falls_back_to_the_baked_in_rules() {
        let baked = parse_rules(DEFAULT_RULES_YAML).unwrap();
        for broken in ["rules: [", "not: yaml: at: all", "rules:\n  - id: x\n"] {
            let got = parse_or_default(broken);
            assert_eq!(got.len(), baked.len(), "override {broken:?}");
        }
    }

    #[test]
    fn baked_in_rules_parse_and_meet_the_contract() {
        // parse_rules checks that ids are unique and every rule has a
        // runbook_url, so a bad rules.yaml fails this test in CI.
        let rules = parse_rules(DEFAULT_RULES_YAML).expect("baked-in rules.yaml must parse");
        assert!(!rules.is_empty());
    }

    #[test]
    fn missing_runbook_is_rejected() {
        let yaml = r#"
version: 1
rules:
  - id: x
    title: no runbook
    runbook_url: ""
    tenant_id: t
    source: { type: timeseries }
    comparison: gt
    threshold: 1
"#;
        assert!(parse_rules(yaml).is_err());
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let yaml = r#"
version: 1
rules:
  - { id: dup, title: a, runbook_url: u, tenant_id: t, source: { type: timeseries }, comparison: gt, threshold: 1 }
  - { id: dup, title: b, runbook_url: u, tenant_id: t, source: { type: timeseries }, comparison: gt, threshold: 1 }
"#;
        assert!(parse_rules(yaml).is_err());
    }

    #[test]
    fn comparisons_breach_correctly() {
        assert!(Comparison::Gt.breached(2.0, 1.0));
        assert!(!Comparison::Gt.breached(1.0, 1.0));
        assert!(Comparison::Gte.breached(1.0, 1.0));
        assert!(Comparison::Lt.breached(0.5, 0.99));
        assert!(!Comparison::Lt.breached(1.0, 0.99));
        assert!(Comparison::Lte.breached(0.99, 0.99));
    }
}
