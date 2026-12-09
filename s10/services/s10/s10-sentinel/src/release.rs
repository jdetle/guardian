use std::collections::{HashMap, HashSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use s10_core::{
    pg_store::{AiReleaseCohort, PostgresRawStore},
    store::AlertStateRow,
};
use sha2::{Digest, Sha256};

use crate::rules::Rule;

pub async fn evaluate(
    store: &PostgresRawStore,
    rule: &Rule,
    min_attempts: i64,
    now_ms: i64,
    prior: &HashMap<String, AlertStateRow>,
) -> anyhow::Result<Vec<(Rule, f64, bool)>> {
    let from_ms = now_ms.saturating_sub(rule.window_minutes * 60_000);
    let cohorts = store
        .ai_release_cohorts(&rule.tenant_id, from_ms, now_ms, min_attempts)
        .await?;
    let console_url = std::env::var("S10_CONSOLE_URL").unwrap_or_default();
    Ok(evaluations(
        rule,
        cohorts,
        from_ms,
        now_ms,
        &console_url,
        prior,
    ))
}

fn evaluations(
    rule: &Rule,
    cohorts: Vec<AiReleaseCohort>,
    from_ms: i64,
    to_ms: i64,
    console_url: &str,
    prior: &HashMap<String, AlertStateRow>,
) -> Vec<(Rule, f64, bool)> {
    let prefix = format!("{}/", rule.id);
    let mut seen = HashSet::new();
    let mut rows = Vec::new();

    for cohort in cohorts {
        let identity = serde_json::json!([cohort.service, cohort.operation, cohort.release]);
        let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(identity.to_string().as_bytes()));
        let id = format!("{prefix}{digest}");
        let rate = cohort.failures as f64 / cohort.attempts as f64;
        let breached = rule.comparison.breached(rate, rule.threshold);
        if !breached && !prior.get(&id).is_some_and(|state| state.status == "firing") {
            continue;
        }
        seen.insert(id.clone());
        let mut scoped = rule.clone();
        scoped.id = id;
        scoped.title = format!(
            "{} · {} / {} / {} ({} of {} failed)",
            rule.title,
            cohort.service,
            cohort.operation,
            cohort.release,
            cohort.failures,
            cohort.attempts,
        );
        scoped.runbook_url = cohort_url(rule, &cohort, from_ms, to_ms, console_url);
        rows.push((scoped, rate, breached));
    }

    // A previously firing cohort can age out or drop below minimum traffic.
    // Resolve that instance and keep the original window available to responders.
    for state in prior.values().filter(|state| {
        state.tenant_id == rule.tenant_id
            && state.rule_id.starts_with(&prefix)
            && state.status == "firing"
            && !seen.contains(&state.rule_id)
    }) {
        let mut scoped = rule.clone();
        scoped.id.clone_from(&state.rule_id);
        scoped.title.clone_from(&state.title);
        scoped.runbook_url.clone_from(&state.runbook_url);
        rows.push((scoped, 0.0, false));
    }

    rows
}

fn cohort_url(
    rule: &Rule,
    cohort: &AiReleaseCohort,
    from_ms: i64,
    to_ms: i64,
    console_url: &str,
) -> String {
    let path = format!("{}/llm", console_url.trim_end_matches('/'));
    let Ok(mut url) = reqwest::Url::parse(&path) else {
        return rule.runbook_url.clone();
    };
    url.query_pairs_mut()
        .append_pair("tab", "generations")
        .append_pair("tenant", &rule.tenant_id)
        .append_pair("service", &cohort.service)
        .append_pair("operation", &cohort.operation)
        .append_pair("release", &cohort.release)
        .append_pair("from", &from_ms.to_string())
        .append_pair("to", &to_ms.to_string());
    url.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{next_state, rules, Prior};

    #[test]
    fn rollout_pages_once_and_links_to_the_exact_release_window() {
        let rule = rules::parse_rules(rules::DEFAULT_RULES_YAML)
            .unwrap()
            .into_iter()
            .find(|rule| matches!(rule.source, rules::Source::AiReleaseFailureRate { .. }))
            .unwrap();
        let cohort = |failures| AiReleaseCohort {
            service: "studio".into(),
            release: "v2+build".into(),
            operation: "compose / draft".into(),
            attempts: 20,
            failures,
        };
        let mut prior = HashMap::new();
        let console = "https://test.example";
        assert!(evaluations(&rule, vec![cohort(1)], 1, 60_000, console, &prior).is_empty());
        let rows = evaluations(&rule, vec![cohort(4)], 1, 60_000, console, &prior);
        assert_eq!(rows.len(), 1);
        let (first, rate, breached) = &rows[0];
        assert_eq!(*rate, 0.2);
        let first_event = next_state(None, *breached, 60_000, 240 * 60_000);
        assert_eq!(first_event.notify, Some("firing"));
        let url = reqwest::Url::parse(&first.runbook_url).unwrap();
        assert_eq!(url.path(), "/llm");
        let query: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["tenant"], rule.tenant_id);
        assert_eq!(query["release"], "v2+build");
        assert_eq!(query["operation"], "compose / draft");
        assert_eq!(
            (query["from"].as_ref(), query["to"].as_ref()),
            ("1", "60000")
        );

        prior.insert(
            first.id.clone(),
            AlertStateRow {
                rule_id: first.id.clone(),
                tenant_id: first.tenant_id.clone(),
                status: "firing".into(),
                since_ms: 60_000,
                last_value: *rate,
                last_eval_ms: 60_000,
                last_notified_ms: Some(60_000),
                title: first.title.clone(),
                severity: first.severity.clone(),
                runbook_url: first.runbook_url.clone(),
                threshold: first.threshold,
                comparison: first.comparison.as_str().into(),
            },
        );

        let rows = evaluations(&rule, vec![cohort(5)], 2, 60_001, console, &prior);
        assert_eq!(rows[0].0.id, first.id);
        let next_event = next_state(
            Some(Prior {
                firing: true,
                since_ms: 60_000,
                last_notified_ms: Some(60_000),
            }),
            rows[0].2,
            60_001,
            240 * 60_000,
        );
        assert_eq!(next_event.notify, None);
        let resolved = evaluations(&rule, vec![], 3, 60_002, console, &prior);
        assert_eq!(resolved[0].0.id, first.id);
        assert!(!resolved[0].2);
    }
}
