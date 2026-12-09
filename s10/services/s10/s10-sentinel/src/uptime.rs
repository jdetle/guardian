//! Uptime checks. One HTTP request per configured target, run at the start of
//! every sentinel run so the `uptime` and `absence` rules see fresh results.
//! Results are sent to s10-ingest as `uptime.check` events. They never go
//! straight into Postgres, because ingest writes the WAL first.

use serde::Deserialize;
use std::path::Path;
use std::time::Instant;

pub const DEFAULT_CHECKS_YAML: &str = include_str!("../../alerts/uptime.yaml");

#[derive(Debug, Deserialize)]
struct ChecksFile {
    #[serde(default)]
    version: u32,
    checks: Vec<Check>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Check {
    pub name: String,
    pub url: String,
    #[serde(default = "default_status")]
    pub expected_status: u16,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
}

fn default_status() -> u16 {
    200
}
fn default_timeout() -> u64 {
    10_000
}

#[derive(Debug)]
pub struct CheckResult {
    pub check: Check,
    pub ok: bool,
    pub latency_ms: i64,
    pub status_code: u16,
}

/// Load checks from `S10_UPTIME_CHECKS_PATH` or the baked-in default.
pub fn load_checks() -> Vec<Check> {
    let yaml = match std::env::var("S10_UPTIME_CHECKS_PATH") {
        Ok(path) if !path.is_empty() => match std::fs::read_to_string(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(path = %path, error = %e, "failed to read S10_UPTIME_CHECKS_PATH; falling back to baked-in checks");
                DEFAULT_CHECKS_YAML.to_string()
            }
        },
        _ => DEFAULT_CHECKS_YAML.to_string(),
    };
    parse_checks(&yaml).unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to parse uptime checks; running ZERO checks this cycle");
        Vec::new()
    })
}

pub fn parse_checks(yaml: &str) -> anyhow::Result<Vec<Check>> {
    let parsed: ChecksFile = serde_yaml::from_str(yaml)?;
    if parsed.version != 1 {
        anyhow::bail!("unsupported uptime-checks version: {}", parsed.version);
    }
    let mut seen = std::collections::BTreeSet::new();
    for c in &parsed.checks {
        if c.name.trim().is_empty() || c.url.trim().is_empty() {
            anyhow::bail!("uptime check with empty name or url");
        }
        if !seen.insert(c.name.clone()) {
            anyhow::bail!("duplicate uptime check name: {}", c.name);
        }
    }
    Ok(parsed.checks)
}

/// Run every check at once. A timeout or connection error is recorded as
/// ok=0 with status_code 0. That counts as downtime, not as a failed run.
pub async fn run_checks(checks: Vec<Check>) -> Vec<CheckResult> {
    let mut set = tokio::task::JoinSet::new();
    for check in checks {
        set.spawn(probe(check));
    }
    let mut out = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(result) => out.push(result),
            Err(e) => tracing::warn!(error = %e, "uptime probe task panicked"),
        }
    }
    out
}

async fn probe(check: Check) -> CheckResult {
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(check.timeout_ms))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(check = %check.name, error = %e, "uptime client build failed");
            return CheckResult {
                check,
                ok: false,
                latency_ms: 0,
                status_code: 0,
            };
        }
    };
    let started = Instant::now();
    let outcome = client.get(&check.url).send().await;
    let latency_ms = started.elapsed().as_millis() as i64;
    match outcome {
        Ok(res) => {
            let status_code = res.status().as_u16();
            CheckResult {
                ok: status_code == check.expected_status,
                latency_ms,
                status_code,
                check,
            }
        }
        Err(e) => {
            tracing::warn!(check = %check.name, error = %e, "uptime check failed");
            CheckResult {
                check,
                ok: false,
                latency_ms,
                status_code: 0,
            }
        }
    }
}

/// Map one result to its `uptime.check` envelope line.
pub fn result_envelope(r: &CheckResult) -> serde_json::Value {
    serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": chrono::Utc::now().to_rfc3339(),
        "kind": "event",
        "name": "uptime.check",
        "source": "own",
        "received_via": "sdk",
        "attributes": { "check": r.check.name, "url": r.check.url },
        "measurements": {
            "ok": if r.ok { 1.0 } else { 0.0 },
            "latency_ms": r.latency_ms as f64,
            "status_code": r.status_code as f64,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_in_checks_parse() {
        let checks = parse_checks(DEFAULT_CHECKS_YAML).expect("baked-in uptime.yaml must parse");
        assert!(!checks.is_empty());
        assert!(checks.iter().any(|c| c.name == "jdetle-com"));
    }

    #[test]
    fn duplicate_or_empty_checks_are_rejected() {
        assert!(parse_checks(
            "version: 1\nchecks:\n  - { name: a, url: u }\n  - { name: a, url: v }\n"
        )
        .is_err());
        assert!(parse_checks("version: 1\nchecks:\n  - { name: '', url: u }\n").is_err());
    }

    #[test]
    fn result_envelope_carries_the_contract() {
        let r = CheckResult {
            check: Check {
                name: "jdetle-com".into(),
                url: "https://jdetle.com/".into(),
                expected_status: 200,
                timeout_ms: 1000,
            },
            ok: true,
            latency_ms: 123,
            status_code: 200,
        };
        let v = result_envelope(&r);
        assert_eq!(v["kind"], "event");
        assert_eq!(v["name"], "uptime.check");
        assert_eq!(v["attributes"]["check"], "jdetle-com");
        assert_eq!(v["measurements"]["ok"], 1.0);
        assert_eq!(v["measurements"]["latency_ms"], 123.0);
        assert_eq!(v["measurements"]["status_code"], 200.0);
        assert_eq!(v["signal_id"].as_str().unwrap().len(), 26);
    }

    #[tokio::test]
    async fn unreachable_url_yields_ok_zero() {
        // Reserved TEST-NET-1 address — connection fails fast.
        let results = run_checks(vec![Check {
            name: "dead".into(),
            url: "http://192.0.2.1:9/".into(),
            expected_status: 200,
            timeout_ms: 700,
        }])
        .await;
        assert_eq!(results.len(), 1);
        assert!(!results[0].ok);
        assert_eq!(results[0].status_code, 0);
    }
}
