//! Rule evaluation. Each kind of rule uses a query the store already has.

use s10_core::store::{
    EnvelopeQuery, GroupBy, LlmCostDim, MetricsGroup, MetricsQuery, MetricsValue, RawStore,
    SortOrder, TimeBucket, MAX_QUERY_LIMIT,
};

use crate::rules::{Rule, Source, Stat};

/// The age we use when an absence check has never seen anything. Big enough
/// to break any sensible threshold, but small enough to survive a trip through
/// JSON and floats (f64::MAX and infinity don't).
const NEVER_SEEN_MINUTES: f64 = 1.0e9;

/// Evaluate one rule to a number the comparison runs against.
pub async fn eval_rule(store: &dyn RawStore, rule: &Rule, now_ms: i64) -> anyhow::Result<f64> {
    let from_ms = now_ms.saturating_sub(rule.window_minutes * 60_000);
    match &rule.source {
        Source::AiReleaseFailureRate { .. } => {
            anyhow::bail!("AI release rules require cohort evaluation")
        }
        Source::Timeseries { kind, name } => {
            let q = EnvelopeQuery {
                tenant_id: Some(rule.tenant_id.clone()),
                kind: kind.clone(),
                name: name.clone(),
                from_ms: Some(from_ms),
                to_ms: Some(now_ms),
                limit: MAX_QUERY_LIMIT,
                ..Default::default()
            };
            let groups = store.aggregate_envelopes(&q, GroupBy::Kind).await?;
            Ok(groups.iter().map(|g| g.count).sum::<i64>() as f64)
        }
        Source::AdaptiveLlmCost { .. } => {
            anyhow::bail!("adaptive spend requires a rolling threshold")
        }
        Source::LlmCost {} => {
            let rows = store
                .llm_cost(
                    Some(&rule.tenant_id),
                    LlmCostDim::Provider,
                    from_ms,
                    now_ms,
                    MAX_QUERY_LIMIT,
                )
                .await?;
            Ok(rows.iter().map(|r| r.cost_usd).sum())
        }
        Source::Metric {
            kind,
            name,
            value,
            stat,
        } => {
            let value = match value.as_deref() {
                None | Some("span_duration_ms") => MetricsValue::SpanDurationMs,
                Some(other) => match other.strip_prefix("measurements.") {
                    Some(key) if !key.is_empty() => MetricsValue::Measurement(key.to_string()),
                    _ => anyhow::bail!("rule {}: invalid metric value {other:?}", rule.id),
                },
            };
            // Day buckets keep the row count tiny for any window up to 7 days.
            // The merge below combines them. For percentiles we take the max
            // across buckets. That overestimates a little, which is fine for
            // thresholds.
            let rows = store
                .metrics_aggregate(&MetricsQuery {
                    tenant: &rule.tenant_id,
                    kind: kind.as_deref().unwrap_or("span"),
                    name,
                    value,
                    group: MetricsGroup::Bucket(TimeBucket::Day),
                    from_ms,
                    to_ms: now_ms,
                    limit: MAX_QUERY_LIMIT,
                })
                .await?;
            let count: i64 = rows.iter().map(|r| r.count).sum();
            let errors: i64 = rows.iter().map(|r| r.error_count).sum();
            let sum: f64 = rows.iter().map(|r| r.sum).sum();
            let pmax = |f: fn(&s10_core::store::MetricsRow) -> f64| {
                rows.iter().map(f).fold(0.0_f64, f64::max)
            };
            Ok(match stat {
                Stat::Count => count as f64,
                Stat::ErrorRate => {
                    if count > 0 {
                        errors as f64 / count as f64
                    } else {
                        0.0
                    }
                }
                Stat::Avg => {
                    if count > 0 {
                        sum / count as f64
                    } else {
                        0.0
                    }
                }
                Stat::P50 => pmax(|r| r.p50),
                Stat::P95 => pmax(|r| r.p95),
                Stat::P99 => pmax(|r| r.p99),
            })
        }
        Source::Absence { kind, name } => {
            let q = EnvelopeQuery {
                tenant_id: Some(rule.tenant_id.clone()),
                kind: kind.clone(),
                name: name.clone(),
                limit: 1,
                order: SortOrder::Newest,
                ..Default::default()
            };
            let rows = store.query_envelopes(&q).await?;
            Ok(match rows.first() {
                Some(r) => (now_ms.saturating_sub(r.ingested_at_ms)) as f64 / 60_000.0,
                None => NEVER_SEEN_MINUTES,
            })
        }
        Source::Uptime { check } => {
            let rows = store
                .metrics_aggregate(&MetricsQuery {
                    tenant: &rule.tenant_id,
                    kind: "event",
                    name: "uptime.check",
                    value: MetricsValue::Measurement("ok".to_string()),
                    group: MetricsGroup::Attribute("check".to_string()),
                    from_ms,
                    to_ms: now_ms,
                    limit: MAX_QUERY_LIMIT,
                })
                .await?;
            // No samples for this check, so assume it's up. Noticing that the
            // checker stopped running is the absence rule's job.
            Ok(rows
                .iter()
                .find(|r| r.key == *check)
                .map(|r| r.avg)
                .unwrap_or(1.0))
        }
    }
}

/// Only prior non-overlapping windows set the baseline. Missing history
/// leaves the configured dollar threshold intact. One spike cannot set the median.
fn spend_threshold(history: [Option<f64>; 3], floor: f64, factor: f64, ceiling: f64) -> f64 {
    let [Some(a), Some(b), Some(c)] = history else {
        return ceiling;
    };
    let mut amounts = [a, b, c];
    amounts.sort_by(f64::total_cmp);
    (amounts[1] * factor).clamp(floor, ceiling)
}

fn operation_cost(rows: &[s10_core::store::LlmCostRow], operation: &str) -> Option<f64> {
    rows.iter()
        .find(|r| r.key == operation && r.calls > 0)
        .map(|r| r.cost_usd)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
}

pub async fn adaptive_spend(
    store: &dyn RawStore,
    rule: &Rule,
    now_ms: i64,
) -> anyhow::Result<Vec<(Rule, f64, bool)>> {
    evaluate_windows(rule, now_ms, |tenant, start, end| {
        store.llm_cost(
            Some(tenant),
            LlmCostDim::Operation,
            start,
            end,
            MAX_QUERY_LIMIT,
        )
    })
    .await
}

async fn evaluate_windows<'a, F>(
    rule: &'a Rule,
    now_ms: i64,
    mut read: impl FnMut(&'a str, i64, i64) -> F,
) -> anyhow::Result<Vec<(Rule, f64, bool)>>
where
    F: std::future::Future<Output = anyhow::Result<Vec<s10_core::store::LlmCostRow>>>,
{
    let Source::AdaptiveLlmCost {
        operation,
        floor_usd,
        factor,
    } = &rule.source
    else {
        anyhow::bail!("expected an adaptive spend rule");
    };
    let mut costs = [None; 4];
    let mut end = now_ms;
    for cost in &mut costs {
        let start = end.saturating_sub(rule.window_minutes * 60_000);
        let rows = read(&rule.tenant_id, start, end).await?;
        *cost = operation_cost(&rows, operation);
        // No need to read older history once the baseline is incomplete.
        if cost.is_none() {
            break;
        }
        end = start;
    }
    // Silence is not evidence of recovery.
    let [Some(current), a, b, c] = costs else {
        return Ok(Vec::new());
    };
    let mut evaluated = rule.clone();
    evaluated.threshold = spend_threshold([a, b, c], *floor_usd, *factor, rule.threshold);
    let breached = evaluated.comparison.breached(current, evaluated.threshold);
    Ok(vec![(evaluated, current, breached)])
}

#[cfg(test)]
mod workload_tests {
    use super::*;

    #[test]
    fn spend_follows_the_workload_within_customer_limits() {
        let limit = |a, b, c| spend_threshold([Some(a), Some(b), Some(c)], 5., 2., 40.);
        assert_eq!(limit(1., 1., 1.), 5.);
        assert_eq!(limit(6., 100., 7.), 14.);
        assert_eq!(limit(8., 10., 12.), 20.);
        assert_eq!(limit(70., 60., 80.), 40.);
        assert_eq!(
            spend_threshold([Some(1.), None, Some(1.)], 5., 2., 40.),
            40.
        );
    }

    #[test]
    fn one_operation_does_not_set_anothers_budget() {
        let row = |key: &str, cost_usd| s10_core::store::LlmCostRow {
            key: key.into(),
            cost_usd,
            calls: 1,
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
        };
        let rows = [row("bulk", 1000.), row("chat", 3.)];
        assert_eq!(operation_cost(&rows, "chat"), Some(3.));
        assert_eq!(operation_cost(&rows, "other"), None);
    }

    const YAML: &str = r#"version: 1
rules:
  - id: shop-chat
    title: Chat spending
    runbook_url: https://example.org/runbook
    tenant_id: shop
    source: { type: adaptive_llm_cost, operation: chat, floor_usd: 5, factor: 2 }
    comparison: gt
    threshold: 40"#;

    #[tokio::test]
    async fn each_cycle_uses_only_this_tenants_preceding_windows() {
        let rule = crate::rules::parse_rules(YAML).unwrap().remove(0);
        let hour = 3_600_000;
        let costs = [6., 7., 30., 15., 8.];
        for (end, threshold, breached) in [(4, 14., true), (5, 30., false)] {
            let result = evaluate_windows(&rule, end * hour, |tenant, start, stop| {
                assert_eq!(tenant, "shop");
                assert_eq!(stop - start, hour);
                std::future::ready(Ok(vec![s10_core::store::LlmCostRow {
                    key: "chat".into(),
                    calls: 1,
                    input_tokens: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    cost_usd: costs[(start / hour) as usize],
                }]))
            })
            .await
            .unwrap();
            assert_eq!(result[0].0.threshold, threshold);
            assert_eq!(result[0].2, breached);
            assert_eq!(rule.threshold, 40.);
        }
        let silent = evaluate_windows(&rule, 5 * hour, |_, _, _| std::future::ready(Ok(vec![])))
            .await
            .unwrap();
        assert!(silent.is_empty());
    }

    #[test]
    fn customer_limits_are_validated_when_rules_load() {
        let yaml = YAML;
        assert!(crate::rules::parse_rules(yaml).is_ok());
        for (valid, bad) in [
            ("floor_usd: 5", "floor_usd: 50"),
            ("factor: 2", "factor: 1"),
            ("operation: chat", "operation: ''"),
            ("factor: 2", "factor: .nan"),
            ("comparison: gt", "comparison: lt"),
        ] {
            assert!(crate::rules::parse_rules(&yaml.replace(valid, bad)).is_err());
        }
    }
}
