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
