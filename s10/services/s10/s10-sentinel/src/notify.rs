//! Webhook notification fan-out.
//!
//! `S10_ALERT_WEBHOOK_URLS` is a comma-separated list of destinations, each
//! optionally prefixed with a payload format:
//!
//!   generic:https://…   JSON body (default when no prefix)
//!   discord:https://…   {"content": "…"} for Discord incoming webhooks
//!   slack:https://…     {"text": "…"} for Slack incoming webhooks
//!   ntfy:https://…      plain-text body + X-Title/X-Priority for ntfy.sh
//!
//! Delivery is best effort. Failures are logged, not returned, so a dead
//! webhook can't stop us saving state or finishing the run.

use crate::rules::Rule;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Generic,
    Discord,
    Slack,
    Ntfy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Webhook {
    pub format: Format,
    pub url: String,
}

/// One notification-worthy transition.
pub struct AlertEvent<'a> {
    pub rule: &'a Rule,
    /// `firing` | `resolved`
    pub status: &'a str,
    pub value: f64,
    pub at_ms: i64,
}

/// Parse the env spec. Known format prefixes are stripped; anything else is
/// treated as a generic URL (so `https://…` works bare).
pub fn parse_webhooks(spec: &str) -> Vec<Webhook> {
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|entry| {
            for (prefix, format) in [
                ("generic:", Format::Generic),
                ("discord:", Format::Discord),
                ("slack:", Format::Slack),
                ("ntfy:", Format::Ntfy),
            ] {
                if let Some(url) = entry.strip_prefix(prefix) {
                    return Webhook {
                        format,
                        url: url.to_string(),
                    };
                }
            }
            Webhook {
                format: Format::Generic,
                url: entry.to_string(),
            }
        })
        .collect()
}

pub fn generic_payload(e: &AlertEvent<'_>) -> serde_json::Value {
    serde_json::json!({
        "rule_id": e.rule.id,
        "title": e.rule.title,
        "status": e.status,
        "value": e.value,
        "threshold": e.rule.threshold,
        "comparison": e.rule.comparison.as_str(),
        "severity": e.rule.severity,
        "runbook_url": e.rule.runbook_url,
        "tenant_id": e.rule.tenant_id,
        "at_ms": e.at_ms,
    })
}

pub fn summary_line(e: &AlertEvent<'_>) -> String {
    let glyph = if e.status == "firing" { "🔴" } else { "✅" };
    format!(
        "{glyph} [{status}] {title} — value {value:.4} {cmp} threshold {threshold} (tenant {tenant})\n{runbook}",
        status = e.status,
        title = e.rule.title,
        value = e.value,
        cmp = e.rule.comparison.as_str(),
        threshold = e.rule.threshold,
        tenant = e.rule.tenant_id,
        runbook = e.rule.runbook_url,
    )
}

/// ntfy priority: firing criticals page loudest, resolutions stay quiet.
pub fn ntfy_priority(e: &AlertEvent<'_>) -> &'static str {
    match (e.status, e.rule.severity.as_str()) {
        ("firing", "critical") => "5",
        ("firing", "warning") => "4",
        ("firing", _) => "3",
        _ => "2",
    }
}

/// Send `e` to every webhook. Returns how many accepted it, so the caller
/// only counts the alert as delivered if at least one did.
pub async fn send_all(client: &reqwest::Client, hooks: &[Webhook], e: &AlertEvent<'_>) -> usize {
    let mut delivered = 0;
    for hook in hooks {
        let req = match hook.format {
            Format::Generic => client.post(&hook.url).json(&generic_payload(e)),
            Format::Discord => client
                .post(&hook.url)
                .json(&serde_json::json!({ "content": summary_line(e) })),
            Format::Slack => client
                .post(&hook.url)
                .json(&serde_json::json!({ "text": summary_line(e) })),
            Format::Ntfy => client
                .post(&hook.url)
                .header("X-Title", format!("s10 alert: {}", e.rule.title))
                .header("X-Priority", ntfy_priority(e))
                .body(summary_line(e)),
        };
        // Slack/Discord webhook URLs are secrets, so log only the host.
        let host = reqwest::Url::parse(&hook.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        match req.send().await {
            Ok(res) if res.status().is_success() => delivered += 1,
            Ok(res) => {
                tracing::warn!(host = %host, status = %res.status(), "alert webhook returned non-2xx");
            }
            Err(err) => {
                tracing::warn!(host = %host, error = %err.without_url(), "alert webhook send failed");
            }
        }
    }
    delivered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::parse_rules;

    fn rule() -> Rule {
        parse_rules(
            r#"
version: 1
rules:
  - id: t1
    title: test rule
    severity: critical
    runbook_url: https://example.com/runbook
    tenant_id: rust-blog
    source: { type: timeseries, kind: bug }
    comparison: gt
    threshold: 5
"#,
        )
        .unwrap()
        .remove(0)
    }

    #[test]
    fn webhook_spec_parses_prefixes_and_bare_urls() {
        let hooks = parse_webhooks(
            "https://a.example/hook, ntfy:https://ntfy.sh/topic ,discord:https://d.example/wh,slack:https://s.example/wh,generic:https://g.example",
        );
        assert_eq!(hooks.len(), 5);
        assert_eq!(hooks[0].format, Format::Generic);
        assert_eq!(hooks[0].url, "https://a.example/hook");
        assert_eq!(hooks[1].format, Format::Ntfy);
        assert_eq!(hooks[1].url, "https://ntfy.sh/topic");
        assert_eq!(hooks[2].format, Format::Discord);
        assert_eq!(hooks[3].format, Format::Slack);
        assert_eq!(hooks[4].format, Format::Generic);
        assert!(parse_webhooks("").is_empty());
    }

    #[test]
    fn generic_payload_carries_the_contract_fields() {
        let r = rule();
        let e = AlertEvent {
            rule: &r,
            status: "firing",
            value: 7.0,
            at_ms: 1_700_000_000_000,
        };
        let p = generic_payload(&e);
        assert_eq!(p["rule_id"], "t1");
        assert_eq!(p["status"], "firing");
        assert_eq!(p["threshold"], 5.0);
        assert_eq!(p["runbook_url"], "https://example.com/runbook");
        assert_eq!(p["tenant_id"], "rust-blog");
    }

    #[test]
    fn summary_and_priority_reflect_status() {
        let r = rule();
        let firing = AlertEvent {
            rule: &r,
            status: "firing",
            value: 7.0,
            at_ms: 0,
        };
        let resolved = AlertEvent {
            rule: &r,
            status: "resolved",
            value: 1.0,
            at_ms: 0,
        };
        assert!(summary_line(&firing).contains("🔴"));
        assert!(summary_line(&firing).contains("https://example.com/runbook"));
        assert!(summary_line(&resolved).contains("✅"));
        assert_eq!(ntfy_priority(&firing), "5");
        assert_eq!(ntfy_priority(&resolved), "2");
    }
}
