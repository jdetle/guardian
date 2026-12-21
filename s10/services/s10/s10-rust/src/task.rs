//! Version 1 task accounting. Only explicitly named metadata leaves the application.
use crate::{EnvelopeBuilder, SignalKind};
use serde_json::Value;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn label<'a>(signal: &'a Value, key: &str, allowed: &[&str]) -> Result<&'a str, &'static str> {
    let value = signal[key].as_str().ok_or("missing task label")?;
    if !(1..=64).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        || (!allowed.is_empty() && !allowed.contains(&value))
    {
        return Err("invalid task label");
    }
    Ok(value)
}

pub fn task_event(signal: &Value) -> Result<EnvelopeBuilder, &'static str> {
    let name = label(signal, "name", &[])?;
    let mut event = EnvelopeBuilder::new(SignalKind::Event)
        .name(name)
        .attr("ai.contract", "1".into());
    let fields: &[(&str, &[&str])];
    let counts: &[&str];
    match name {
        "ai.task.started" => {
            fields = &[];
            counts = &[];
        }
        "ai.task.finished" => {
            fields = &[("outcome", &["success", "failed", "abandoned"])];
            counts = &["duration_ms"];
        }
        "ai.cache.decision" => {
            fields = &[
                (
                    "decision",
                    &["exact", "alias", "miss", "wait", "bypass", "error"],
                ),
                ("policy", &[]),
            ];
            counts = &["lookup_ms"];
        }
        "ai.billing" => {
            fields = &[
                ("attempt", &[]),
                ("source", &["measured", "estimated"]),
                ("price_version", &[]),
            ];
            counts = &[
                "fresh_tokens",
                "read_tokens",
                "write_tokens",
                "output_tokens",
                "usd_micros",
            ];
        }
        "business.outcome" => {
            let currency = label(signal, "currency", &[])?;
            if currency.len() != 3 || !currency.bytes().all(|c| c.is_ascii_uppercase()) {
                return Err("invalid currency");
            }
            fields = &[
                ("reference", &[]),
                ("milestone", &[]),
                ("direction", &["credit", "refund"]),
                ("currency", &[]),
            ];
            counts = &["amount_minor"];
        }
        _ => return Err("unknown task signal"),
    }
    for (key, allowed) in [
        ("task", &[][..]),
        ("operation", &[]),
        ("prompt_version", &[]),
    ]
    .iter()
    .chain(fields)
    {
        event = event.attr(&format!("ai.{key}"), label(signal, key, allowed)?.into());
    }
    for key in counts {
        let value = signal[key]
            .as_u64()
            .filter(|n| *n <= MAX_SAFE_INTEGER)
            .ok_or("invalid count")?;
        event = event.measurement(*key, value as f64);
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_accounting_fixture() {
        let mut rows: Vec<Value> =
            serde_json::from_str(include_str!("../tests/task.json")).unwrap();
        for i in 0..1000 {
            let mut cost = 0.0;
            let mut net = 0.0;
            for row in &mut rows {
                row["task"] = format!("t{i}").into();
                row["operation"] = "faq".into();
                row["prompt_version"] = "v1".into();
                row["prompt"] = "PRIVATE".into();
                let event = task_event(row).unwrap().build();
                assert!(!event.attributes.contains_key("ai.prompt"));
                cost += event
                    .measurements
                    .get("usd_micros")
                    .copied()
                    .unwrap_or_default();
                let sign = if row["direction"] == "refund" {
                    -1.0
                } else {
                    1.0
                };
                net += sign
                    * event
                        .measurements
                        .get("amount_minor")
                        .copied()
                        .unwrap_or_default();
            }
            assert_eq!((cost, net), (200.0, 300.0));
        }
        rows[2]["read_tokens"] = (-1).into();
        assert!(task_event(&rows[2]).is_err());
    }
}
