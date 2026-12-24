//! Provider-attempt telemetry, grouped by logical operation within each tenant.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationDimension {
    Service,
    Operation,
    Release,
    Model,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CostSource {
    Measured,
    Estimated,
    Unknown,
}

pub struct AttemptCost {
    pub usd: Option<f64>,
    pub source: CostSource,
    pub missing_usage: bool,
}

pub fn attempt_cost(env: &Value) -> AttemptCost {
    let measurement = |key: &str| {
        env["measurements"][key]
            .as_f64()
            .or_else(|| env["body"][key].as_f64())
            .filter(|v| *v >= 0.0)
    };
    let input = measurement("input_tokens");
    let output = measurement("output_tokens");
    let missing_usage = input.is_none() || output.is_none();
    let (usd, source) = if let Some(cost) = measurement("cost_usd") {
        (Some(cost), CostSource::Measured)
    } else if let Some((input, output)) = input.zip(output) {
        let cost = if input == 0.0 && output == 0.0 {
            Some(0.0)
        } else {
            crate::pricing::estimate_cost_usd(
                attribute(env, "ai.provider"),
                attribute(env, "ai.model"),
                input as i64,
                output as i64,
            )
        };
        let source = if cost.is_some() {
            CostSource::Estimated
        } else {
            CostSource::Unknown
        };
        (cost, source)
    } else {
        (None, CostSource::Unknown)
    };
    AttemptCost {
        usd,
        source,
        missing_usage,
    }
}

fn attribute<'a>(env: &'a Value, key: &str) -> &'a str {
    env["attributes"][key]
        .as_str()
        .or_else(|| env["body"][key].as_str())
        .unwrap_or_default()
}

pub fn attempt_number(env: &Value) -> Option<u64> {
    let value = &env["attributes"]["ai.attempt"];
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| *n > 0)
}

pub struct OperationSignal {
    tenant: String,
    signal_id: String,
    operation_id: String,
    attempt: Option<u64>,
    outcome: String,
    service: String,
    operation: String,
    release: String,
    model: String,
    trace_id: String,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    first_output_ms: Option<f64>,
    queue_wait_ms: Option<f64>,
    cost: AttemptCost,
}

impl OperationSignal {
    pub fn from_envelope(tenant: String, signal_id: String, env: &Value) -> Option<Self> {
        let operation_id = attribute(env, "ai.operation_id");
        let attempt = match env["name"].as_str()? {
            "ai.operation" => None,
            "ai.generation" => Some(attempt_number(env)?),
            _ => return None,
        };
        if operation_id.is_empty() {
            return None;
        }
        let resource = &env["resource"];
        Some(Self {
            tenant,
            signal_id,
            operation_id: operation_id.to_owned(),
            attempt,
            outcome: attribute(env, "ai.outcome").to_owned(),
            service: resource["service_name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            operation: attribute(env, "ai.operation").to_owned(),
            release: resource["service_version"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            model: attribute(env, "ai.model").to_owned(),
            trace_id: env["trace_context"]["trace_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            start_ms: env["span"]["start_time"].as_i64(),
            end_ms: env["span"]["end_time"].as_i64(),
            first_output_ms: env["measurements"]["first_output_ms"]
                .as_f64()
                .filter(|n| *n >= 0.0),
            queue_wait_ms: env["measurements"]["queue_wait_ms"]
                .as_f64()
                .filter(|n| *n >= 0.0),
            cost: attempt_cost(env),
        })
    }

    fn dimension(&self, group_by: OperationDimension) -> &str {
        match group_by {
            OperationDimension::Service => &self.service,
            OperationDimension::Operation => &self.operation,
            OperationDimension::Release => &self.release,
            OperationDimension::Model => &self.model,
        }
    }
}

#[derive(Default, Serialize)]
pub struct OperationMetrics {
    operations: usize,
    completed: usize,
    failed: usize,
    retry_operations: usize,
    recovered: usize,
    attempts: usize,
    operations_with_unknown_cost: usize,
    attempts_missing_usage: usize,
    measured_attempts: usize,
    estimated_attempts: usize,
    unknown_cost_attempts: usize,
    measured_cost_usd: f64,
    estimated_cost_usd: f64,
    completion_rate: Option<f64>,
    retry_recovery_rate: Option<f64>,
    known_cost_per_completed_usd: Option<f64>,
    first_output_avg_ms: Option<f64>,
    first_output_samples: usize,
    end_to_end_avg_ms: Option<f64>,
    end_to_end_samples: usize,
}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct TraceLink {
    tenant_id: String,
    trace_id: String,
}

#[derive(Default)]
struct Aggregate {
    metrics: OperationMetrics,
    first_output_sum: f64,
    end_to_end_sum: f64,
    traces: BTreeSet<TraceLink>,
}

impl Aggregate {
    fn add(&mut self, root: Option<&OperationSignal>, attempts: &[OperationSignal]) {
        let first = attempts.first().filter(|a| a.attempt == Some(1));
        let last = attempts.last();
        let outcome = root
            .filter(|span| is_terminal(&span.outcome))
            .or(last)
            .map_or("", |span| span.outcome.as_str());
        let retried = last
            .and_then(|a| a.attempt)
            .is_some_and(|attempt| attempt > 1);
        let root_start = root.and_then(|span| span.start_ms);
        let start_ms = root_start.or_else(|| first.and_then(|a| a.start_ms));
        let fallback_queue_ms = if root_start.is_none() {
            first.and_then(|a| a.queue_wait_ms).unwrap_or_default()
        } else {
            0.0
        };
        let end_ms = root
            .and_then(|span| span.end_ms)
            .or_else(|| last.and_then(|a| a.end_ms));
        let m = &mut self.metrics;
        m.operations += 1;
        m.attempts += attempts.len();
        m.completed += usize::from(outcome == "success");
        m.failed += usize::from(outcome == "failure");
        m.retry_operations += usize::from(retried || last.is_some_and(|a| a.outcome == "retry"));
        m.recovered += usize::from(retried && outcome == "success");
        m.operations_with_unknown_cost +=
            usize::from(attempts.iter().any(|a| a.cost.usd.is_none()));
        let mut first_output: Option<f64> = None;
        for a in attempts {
            m.attempts_missing_usage += usize::from(a.cost.missing_usage);
            match a.cost.source {
                CostSource::Measured => {
                    m.measured_attempts += 1;
                    m.measured_cost_usd += a.cost.usd.unwrap_or_default();
                }
                CostSource::Estimated => {
                    m.estimated_attempts += 1;
                    m.estimated_cost_usd += a.cost.usd.unwrap_or_default();
                }
                CostSource::Unknown => m.unknown_cost_attempts += 1,
            }
            if let Some((start, output)) = a.start_ms.zip(a.first_output_ms) {
                if let Some(elapsed) = elapsed_ms(start_ms, start) {
                    let value = fallback_queue_ms + elapsed + output;
                    first_output = Some(first_output.map_or(value, |current| current.min(value)));
                }
            }
        }
        for signal in root
            .into_iter()
            .chain(attempts)
            .filter(|span| !span.trace_id.is_empty())
        {
            if self.traces.len() == 5 {
                break;
            }
            self.traces.insert(TraceLink {
                tenant_id: signal.tenant.clone(),
                trace_id: signal.trace_id.clone(),
            });
        }
        if let Some(ms) = first_output {
            m.first_output_samples += 1;
            self.first_output_sum += ms;
        }
        if is_terminal(outcome) {
            if let Some(ms) = end_ms.and_then(|end| elapsed_ms(start_ms, end)) {
                m.end_to_end_samples += 1;
                self.end_to_end_sum += fallback_queue_ms + ms;
            }
        }
    }

    fn finish(mut self) -> OperationMetrics {
        let m = &mut self.metrics;
        let ratio = |value: f64, count: usize| (count > 0).then_some(value / count as f64);
        m.completion_rate = ratio(m.completed as f64, m.operations);
        m.retry_recovery_rate = ratio(m.recovered as f64, m.retry_operations);
        if m.measured_attempts + m.estimated_attempts > 0 {
            m.known_cost_per_completed_usd =
                ratio(m.measured_cost_usd + m.estimated_cost_usd, m.completed);
        }
        m.first_output_avg_ms = ratio(self.first_output_sum, m.first_output_samples);
        m.end_to_end_avg_ms = ratio(self.end_to_end_sum, m.end_to_end_samples);
        self.metrics
    }
}

fn is_terminal(outcome: &str) -> bool {
    matches!(outcome, "success" | "failure")
}

fn elapsed_ms(start: Option<i64>, end: i64) -> Option<f64> {
    end.checked_sub(start?)
        .filter(|elapsed| *elapsed >= 0)
        .map(|elapsed| elapsed as f64)
}

#[derive(Serialize)]
struct OperationGroup {
    key: String,
    metrics: OperationMetrics,
    sample_traces: BTreeSet<TraceLink>,
}

#[derive(Serialize)]
pub struct OperationReport {
    totals: OperationMetrics,
    groups: Vec<OperationGroup>,
}

pub fn report(rows: Vec<OperationSignal>, group_by: OperationDimension) -> OperationReport {
    scoped_report(rows, group_by, None, None)
}

/// Select complete operations by their final attempt, keeping retry costs together.
pub fn scoped_report(
    rows: Vec<OperationSignal>,
    group_by: OperationDimension,
    service: Option<&str>,
    operation: Option<&str>,
) -> OperationReport {
    let mut operations: BTreeMap<(String, String), Vec<OperationSignal>> = BTreeMap::new();
    let mut signals = HashSet::new();
    for row in rows {
        if signals.insert((row.tenant.clone(), row.signal_id.clone())) {
            operations
                .entry((row.tenant.clone(), row.operation_id.clone()))
                .or_default()
                .push(row);
        }
    }
    let mut totals = Aggregate::default();
    let mut groups = BTreeMap::<String, Aggregate>::new();
    for signals in operations.values_mut() {
        signals.sort_by_key(|span| (span.attempt, span.end_ms));
        let (roots, attempts) =
            signals.split_at(signals.partition_point(|span| span.attempt.is_none()));
        let root = roots.last();
        if attempts.is_empty() && (service.is_some() || operation.is_some()) {
            continue;
        }
        // Model fallbacks are charged to the last attempt's model so each
        // operation and all its spending belong to exactly one group.
        let Some(representative) = attempts.last().or(root) else {
            continue;
        };
        if service.is_some_and(|s| s != representative.service)
            || operation.is_some_and(|o| o != representative.operation)
        {
            continue;
        }
        let dimension = representative.dimension(group_by);
        totals.add(root, attempts);
        groups
            .entry(dimension.to_owned())
            .or_default()
            .add(root, attempts);
    }
    let mut groups: Vec<_> = groups
        .into_iter()
        .map(|(key, mut group)| {
            let sample_traces = std::mem::take(&mut group.traces);
            OperationGroup {
                key,
                metrics: group.finish(),
                sample_traces,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.metrics
            .operations
            .cmp(&a.metrics.operations)
            .then_with(|| a.key.cmp(&b.key))
    });
    OperationReport {
        totals: totals.finish(),
        groups,
    }
}

#[test]
fn final_attempt_filters_exclude_root_only_operations() {
    let root = || {
        OperationSignal::from_envelope(
            "demo".into(),
            "root".into(),
            &serde_json::json!({
                "name":"ai.operation", "attributes":{"ai.operation_id":"op"},
                "resource":{"service_name":"generator"}
            }),
        )
        .unwrap()
    };
    assert_eq!(
        report(vec![root()], OperationDimension::Release)
            .totals
            .operations,
        1
    );
    assert_eq!(
        scoped_report(
            vec![root()],
            OperationDimension::Release,
            Some("generator"),
            None
        )
        .totals
        .operations,
        0
    );
}
