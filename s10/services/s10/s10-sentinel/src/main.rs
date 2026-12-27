//! s10-sentinel checks alert rules. It runs as a cron Container Apps Job. Each
//! run:
//! 1. loads the rules and checks each one against Postgres;
//! 2. compares the result with the saved `alert_states`;
//! 3. posts to `S10_ALERT_WEBHOOK_URLS` when a rule changes state (and again
//!    from time to time while it keeps firing);
//! 4. sends `alert.fired` / `alert.resolved` envelopes back into s10 through
//!    the ingest HTTP API, then exits.
//!
//! It goes through ingest instead of writing to the table because only
//! s10-ingest writes raw_envelopes (it writes the WAL first).
//!
//! Env:
//!   DATABASE_URL              required — read queries + alert_states writes
//!   S10_ALERT_WEBHOOK_URLS    optional — see notify.rs for the format
//!   S10_INGEST_URL            optional — enables alert.* envelope emission
//!   S10_INGEST_KEY            optional — bearer for the `_platform` tenant
//!   S10_ALERT_RULES_PATH      optional — override the baked-in rules.yaml
//!   S10_CONSOLE_URL           console origin for release cohort links
//!   S10_BUG_SMS_TENANTS …     optional — text new bug issues via ACS SMS;
//!                             see bug_sms.rs for the full list

use std::collections::HashMap;

use anyhow::Context;
use s10_core::pg_store::{run_migrations, PostgresRawStore};
use s10_core::store::{AlertStateRow, RawStore};

mod acs;
mod bug_sms;
mod eval;
mod impact;
mod notify;
mod release;
mod rules;
mod uptime;

use notify::AlertEvent;
use rules::Rule;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _telemetry = s10_core::observability::init("s10-sentinel", false);

    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL required")?;
    let webhooks = std::env::var("S10_ALERT_WEBHOOK_URLS")
        .map(|s| notify::parse_webhooks(&s))
        .unwrap_or_default();
    let ingest = match (
        std::env::var("S10_INGEST_URL").ok(),
        std::env::var("S10_INGEST_KEY").ok(),
    ) {
        (Some(url), Some(key)) if !url.is_empty() && !key.is_empty() => Some((url, key)),
        _ => {
            tracing::warn!(
                "S10_INGEST_URL/S10_INGEST_KEY unset — alert.* envelopes will not be emitted"
            );
            None
        }
    };
    if webhooks.is_empty() {
        tracing::warn!("S10_ALERT_WEBHOOK_URLS unset — transitions persist but notify nobody");
    }

    let store = PostgresRawStore::connect(&database_url).await?;
    // Same migrations as ingest and query. They're safe to run twice and take
    // a lock, so running while a service deploys is fine.
    run_migrations(store.pool()).await?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .context("build http client")?;

    // Run the synthetic checks first, so the uptime and absence rules below
    // can see this run's results. They go through ingest, which adds a little
    // lag, but ingest is fast and the rules look at earlier runs too.
    let checks = uptime::load_checks();
    if !checks.is_empty() {
        let results = uptime::run_checks(checks).await;
        for r in &results {
            tracing::info!(check = %r.check.name, ok = r.ok, latency_ms = r.latency_ms, status = r.status_code, "uptime check");
        }
        if let Some((url, key)) = &ingest {
            let ndjson = results
                .iter()
                .map(|r| uptime::result_envelope(r).to_string())
                .collect::<Vec<_>>()
                .join("\n");
            post_envelopes(&client, url, key, ndjson).await;
        } else {
            tracing::warn!("uptime results not persisted — ingest env unset");
        }
    }

    // Text new bug issues to a phone. Runs before the rules so a broken rules
    // file can't silence it. It never fails the run.
    match bug_sms::Config::from_env() {
        Ok(Some(cfg)) => {
            bug_sms::run(&store, &client, &cfg, chrono::Utc::now().timestamp_millis()).await;
        }
        Ok(None) => {}
        Err(e) => tracing::error!(error = %e, "bug SMS is misconfigured and will not send"),
    }

    let loaded = rules::load_rules();
    if loaded.is_empty() {
        // Exit non-zero so the cron job shows red instead of quietly
        // evaluating nothing (the dead-man rule included).
        anyhow::bail!("no alert rules loaded");
    }
    tracing::info!(
        rules = loaded.len(),
        webhooks = webhooks.len(),
        "sentinel cycle starting"
    );

    let prior: HashMap<String, AlertStateRow> = store
        .list_alert_states()
        .await?
        .into_iter()
        .map(|s| (s.rule_id.clone(), s))
        .collect();

    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut failures = 0usize;

    let mut evaluations = Vec::new();
    for rule in &loaded {
        let result = match rule.source {
            rules::Source::AdaptiveLlmCost { .. } => {
                eval::adaptive_spend(&store, rule, now_ms).await
            }
            rules::Source::AiReleaseFailureRate { min_attempts } => {
                release::evaluate(&store, rule, min_attempts, now_ms, &prior).await
            }
            _ => eval::eval_rule(&store, rule, now_ms).await.map(|value| {
                vec![(
                    rule.clone(),
                    value,
                    rule.comparison.breached(value, rule.threshold),
                )]
            }),
        };
        match result {
            Ok(rows) => evaluations.extend(rows),
            Err(e) => {
                // One broken rule must not stop the cycle; its state simply
                // doesn't advance this round.
                tracing::error!(rule = %rule.id, error = %e, "rule evaluation failed");
                failures += 1;
            }
        }
    }
    if failures == loaded.len() {
        anyhow::bail!("every rule failed this cycle");
    }

    let mut persist_failures = 0usize;
    for (rule, value, breached) in &evaluations {
        let value = *value;
        let prev = prior
            .get(&rule.id)
            .filter(|p| p.tenant_id == rule.tenant_id)
            .map(|p| Prior {
                firing: p.status == "firing",
                since_ms: p.since_ms,
                last_notified_ms: p.last_notified_ms,
            });
        let next = next_state(prev, *breached, now_ms, rule.renotify_minutes * 60_000);
        let status = if next.firing { "firing" } else { "ok" };
        let since_ms = next.since_ms;
        let mut last_notified_ms = prev.and_then(|p| p.last_notified_ms);

        if let Some(event_status) = next.notify {
            if next.firing && !prev.is_some_and(|p| p.firing) {
                last_notified_ms = None;
            }
            tracing::info!(rule = %rule.id, status = event_status, value, threshold = rule.threshold, "alert transition");
            let event = AlertEvent {
                rule,
                status: event_status,
                value,
                at_ms: now_ms,
            };
            let delivered = notify::send_all(&client, &webhooks, &event).await;
            // Only count it as notified if someone got it. Otherwise a Slack
            // outage would mute the alert until the renotify interval passed.
            if delivered > 0 || webhooks.is_empty() {
                last_notified_ms = Some(now_ms);
            }
            if let Some((url, key)) = &ingest {
                emit_alert_envelope(&client, url, key, rule, event_status, value).await;
            }
        }

        let row = AlertStateRow {
            rule_id: rule.id.clone(),
            tenant_id: rule.tenant_id.clone(),
            status: status.to_string(),
            since_ms,
            last_value: value,
            last_eval_ms: now_ms,
            last_notified_ms,
            title: rule.title.clone(),
            severity: rule.severity.clone(),
            runbook_url: rule.runbook_url.clone(),
            threshold: rule.threshold,
            comparison: rule.comparison.as_str().to_string(),
        };
        if let Err(e) = store.upsert_alert_state(&row).await {
            tracing::error!(rule = %rule.id, error = %e, "failed to persist alert state");
            persist_failures += 1;
        }
    }

    tracing::info!(
        rules = loaded.len(),
        failures,
        persist_failures,
        "sentinel cycle complete"
    );
    if persist_failures > 0 && persist_failures == evaluations.len() {
        anyhow::bail!("failed to persist every evaluated alert state this cycle");
    }
    Ok(())
}

/// Record each state change in s10 itself, as an event under the tenant the
/// ingest key belongs to (`_platform`). This is best effort: if ingest is down
/// the run still succeeds, since the webhook has already gone out.
async fn emit_alert_envelope(
    client: &reqwest::Client,
    ingest_url: &str,
    ingest_key: &str,
    rule: &Rule,
    status: &str,
    value: f64,
) {
    let name = if status == "firing" {
        "alert.fired"
    } else {
        "alert.resolved"
    };
    let envelope = serde_json::json!({
        "schema_version": "s10/2",
        "signal_id": s10_schema::ulid::Ulid::generate().to_string(),
        "occurred_at": chrono::Utc::now().to_rfc3339(),
        "kind": "event",
        "name": name,
        "source": "own",
        "received_via": "sdk",
        "attributes": {
            "rule_id": rule.id,
            "title": rule.title,
            "severity": rule.severity,
            "runbook_url": rule.runbook_url,
            "rule_tenant": rule.tenant_id,
        },
        "measurements": { "value": value, "threshold": rule.threshold },
    });

    post_envelopes(client, ingest_url, ingest_key, envelope.to_string()).await;
}

/// POST an NDJSON batch to s10-ingest. Best effort: failures are logged, not
/// returned.
async fn post_envelopes(
    client: &reqwest::Client,
    ingest_url: &str,
    ingest_key: &str,
    ndjson: String,
) {
    let res = client
        .post(format!("{}/v2/envelopes", ingest_url.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {ingest_key}"))
        .header("Content-Type", "application/x-ndjson")
        .body(ndjson)
        .send()
        .await;
    match res {
        Ok(r) if !r.status().is_success() => {
            tracing::warn!(status = %r.status(), "envelope ingest returned non-2xx");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "envelope ingest failed"),
    }
}

/// What we knew about a rule after its last evaluation.
#[derive(Debug, Clone, Copy)]
struct Prior {
    firing: bool,
    since_ms: i64,
    last_notified_ms: Option<i64>,
}

/// A rule's new state, and whether to send a notification about it.
#[derive(Debug, PartialEq, Eq)]
struct Next {
    firing: bool,
    since_ms: i64,
    /// `Some("firing")` or `Some("resolved")` when we should notify.
    notify: Option<&'static str>,
}

/// The alert state machine:
/// - ok -> breached: start firing and notify.
/// - firing -> still breached: notify again once `renotify_ms` has passed
///   since the last notification that actually got through.
/// - firing -> fine: resolve and notify.
/// - ok -> fine: nothing.
fn next_state(prev: Option<Prior>, breached: bool, now_ms: i64, renotify_ms: i64) -> Next {
    let was_firing = prev.is_some_and(|p| p.firing);
    let since = prev.map_or(now_ms, |p| p.since_ms);
    match (was_firing, breached) {
        (true, true) => {
            let due = prev
                .and_then(|p| p.last_notified_ms)
                .map_or(true, |t| now_ms - t >= renotify_ms);
            Next {
                firing: true,
                since_ms: since,
                notify: due.then_some("firing"),
            }
        }
        (false, true) => Next {
            firing: true,
            since_ms: now_ms,
            notify: Some("firing"),
        },
        (true, false) => Next {
            firing: false,
            since_ms: now_ms,
            notify: Some("resolved"),
        },
        (false, false) => Next {
            firing: false,
            since_ms: since,
            notify: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn firing(since_ms: i64, last_notified_ms: Option<i64>) -> Option<Prior> {
        Some(Prior {
            firing: true,
            since_ms,
            last_notified_ms,
        })
    }

    #[test]
    fn first_breach_fires_and_notifies() {
        let n = next_state(None, true, 10 * HOUR, 4 * HOUR);
        assert_eq!(
            n,
            Next {
                firing: true,
                since_ms: 10 * HOUR,
                notify: Some("firing")
            }
        );
    }

    #[test]
    fn still_firing_waits_for_the_renotify_interval() {
        let quiet = next_state(firing(0, Some(HOUR)), true, 2 * HOUR, 4 * HOUR);
        assert_eq!(quiet.notify, None);
        assert_eq!(quiet.since_ms, 0, "keeps the original start time");
        let due = next_state(firing(0, Some(HOUR)), true, 5 * HOUR, 4 * HOUR);
        assert_eq!(due.notify, Some("firing"));
    }

    #[test]
    fn a_firing_alert_nobody_heard_about_retries_next_cycle() {
        // last_notified is None when every webhook failed.
        let n = next_state(firing(0, None), true, 1, 4 * HOUR);
        assert_eq!(n.notify, Some("firing"));
    }

    #[test]
    fn recovery_resolves_and_quiet_stays_quiet() {
        let resolved = next_state(firing(0, Some(0)), false, 3 * HOUR, 4 * HOUR);
        assert_eq!(
            resolved,
            Next {
                firing: false,
                since_ms: 3 * HOUR,
                notify: Some("resolved")
            }
        );
        let quiet = next_state(None, false, 3 * HOUR, 4 * HOUR);
        assert_eq!(quiet.notify, None);
    }
}
