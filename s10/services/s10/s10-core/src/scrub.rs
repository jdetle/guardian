//! PII scrubbing for envelopes before WAL write.
//!
//! Rules are loaded once at process start. By default the baked-in
//! ruleset (mirroring `services/s10/scrub-rules.yaml`) is used. Set
//! `S10_SCRUB_RULES_PATH=/path/to/scrub-rules.yaml` to override.
//!
//! To add a rule, edit `scrub-rules.yaml` and add a matching test fixture in
//! this file. CI fails if a rule in the YAML has no fixture that it matches.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use std::path::Path;

const DEFAULT_RULES_YAML: &str = include_str!("../../scrub-rules.yaml");

#[derive(Debug, Deserialize)]
struct RulesFile {
    #[serde(default)]
    version: u32,
    rules: Vec<RuleSpec>,
}

#[derive(Debug, Deserialize)]
struct RuleSpec {
    label: String,
    pattern: String,
    #[serde(default)]
    keep_prefix: bool,
}

#[derive(Debug)]
struct CompiledRule {
    label: String,
    re: Regex,
    keep_prefix: bool,
}

static RULES: Lazy<Vec<CompiledRule>> = Lazy::new(load_rules);

fn load_rules() -> Vec<CompiledRule> {
    let yaml = match std::env::var("S10_SCRUB_RULES_PATH") {
        Ok(path) if !path.is_empty() => match std::fs::read_to_string(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(path = %path, error = %e, "failed to read S10_SCRUB_RULES_PATH; falling back to baked-in rules");
                DEFAULT_RULES_YAML.to_string()
            }
        },
        _ => DEFAULT_RULES_YAML.to_string(),
    };
    compile_rules(&yaml).unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to compile scrub rules; falling back to empty ruleset (PII WILL NOT BE REDACTED)");
        Vec::new()
    })
}

fn compile_rules(yaml: &str) -> anyhow::Result<Vec<CompiledRule>> {
    let parsed: RulesFile = serde_yaml::from_str(yaml)?;
    if parsed.version != 1 {
        anyhow::bail!("unsupported scrub-rules version: {}", parsed.version);
    }
    let mut out = Vec::with_capacity(parsed.rules.len());
    for r in parsed.rules {
        let re = Regex::new(&r.pattern)
            .map_err(|e| anyhow::anyhow!("rule {} pattern invalid: {}", r.label, e))?;
        out.push(CompiledRule {
            label: r.label,
            re,
            keep_prefix: r.keep_prefix,
        });
    }
    Ok(out)
}

/// Scrub PII from a string and return the cleaned-up version.
///
/// If you also need a per-rule count of what was replaced, use
/// [`scrub_with_audit`].
pub fn scrub(input: &str) -> String {
    scrub_with_audit(input).0
}

/// Scrub a string and return `(redacted, hits_per_rule)` where
/// `hits_per_rule` is keyed by rule label.
pub fn scrub_with_audit(input: &str) -> (String, std::collections::BTreeMap<String, u32>) {
    let mut output = input.to_string();
    let mut hits: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for rule in RULES.iter() {
        let mut count = 0u32;
        output = rule
            .re
            .replace_all(&output, |caps: &regex::Captures| {
                count += 1;
                if rule.keep_prefix && caps.len() > 1 {
                    let prefix = caps.get(1).map_or("", |m| m.as_str());
                    format!("{}[REDACTED:{}]", prefix, rule.label)
                } else {
                    format!("[REDACTED:{}]", rule.label)
                }
            })
            .to_string();
        if count > 0 {
            hits.insert(rule.label.clone(), count);
        }
    }
    (output, hits)
}

/// Scrub a `SignalEnvelope` in place.
/// Only `kind=Bug`, `kind=Log` and `ai.generation` spans are changed. Everything
/// else is left alone. Returns per-rule hit counts summed over every scrubbed
/// field, so the caller can save them with `RawStore::insert_scrub_events`.
pub fn scrub_envelope(
    env: &mut s10_schema::envelope::SignalEnvelope,
) -> std::collections::BTreeMap<String, u32> {
    use s10_schema::envelope::SignalKind;
    let mut total: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    // Bugs and logs carry free-form text (stacks, messages) where PII can
    // hide. ai.generation spans carry prompt and completion text in an object
    // body. Those are the places text is allowed. Eval is left out on purpose:
    // eval envelopes hold structured scores, not user PII, so scrubbing would
    // cost regex time and could mangle score strings for no gain. ai.usage
    // events are also skipped: they must not contain prompt or completion
    // text in the first place. Generations are where that text goes.
    let is_ai_generation =
        env.kind == SignalKind::Span && env.name.as_deref() == Some("ai.generation");
    if !(matches!(env.kind, SignalKind::Bug | SignalKind::Log) || is_ai_generation) {
        return total;
    }

    let mut merge = |hits: std::collections::BTreeMap<String, u32>| {
        for (k, v) in hits {
            *total.entry(k).or_insert(0) += v;
        }
    };

    if let Some(bug) = env.bug.as_mut() {
        for frame in &mut bug.frames {
            for text in [frame.path.as_mut(), frame.function.as_mut()]
                .into_iter()
                .flatten()
            {
                let (out, hits) = scrub_with_audit(text);
                *text = out;
                merge(hits);
            }
        }
        if let Some(stack) = bug.stack.as_mut() {
            let (out, hits) = scrub_with_audit(stack);
            *stack = out;
            merge(hits);
        }
    }

    if let Some(log) = env.log.as_mut() {
        if let Some(stack) = log.stack.as_mut() {
            let (out, hits) = scrub_with_audit(stack);
            *stack = out;
            merge(hits);
        }
    }

    match env.body.as_mut() {
        Some(serde_json::Value::String(s)) => {
            let (scrubbed, hits) = scrub_with_audit(s);
            *s = scrubbed;
            merge(hits);
        }
        // Only one level deep. That covers {prompt, completion} on
        // ai.generation spans and flat structured bodies on bugs and logs.
        // Nested values are left as they are, because clients are expected
        // to keep free-form text at the top level.
        Some(serde_json::Value::Object(map)) => {
            for v in map.values_mut() {
                if let serde_json::Value::String(s) = v {
                    let (scrubbed, hits) = scrub_with_audit(s);
                    *s = scrubbed;
                    merge(hits);
                }
            }
        }
        _ => {}
    }

    total
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each tuple: (rule_label, fixture_with_secret).
    /// CI checks that every label in `scrub-rules.yaml` has a fixture here.
    fn fixtures() -> Vec<(&'static str, &'static str)> {
        vec![
            ("auth_header", "Authorization: Bearer abc.def.ghiJKLmnoPQR012345=="),
            ("cookie", "Cookie: session=opaque-value-here-1234567890"),
            ("email", "ping me at john.doe@example.com please"),
            ("aws_key", "id=AKIAIOSFODNN7EXAMPLE end"),
            ("stripe_live_key", concat!("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc")),
            ("stripe_test_key", concat!("sk_test_", "4eC39HqLyjWDarjtT1zdp7dc")),
            ("github_pat", "ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
            ("github_oauth", "gho_abcdefghijklmnopqrstuvwxyz0123456789"),
            ("github_user_to_server", "ghu_abcdefghijklmnopqrstuvwxyz0123456789"),
            ("github_server_to_server", "ghs_abcdefghijklmnopqrstuvwxyz0123456789"),
            ("aws_secret", "aws_secret_access_key = 'wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY'"),
            ("openai_key", concat!("sk-aaaaaaaaaaaaaaaaaaaa", "T3BlbkFJbbbbbbbbbbbbbbbbbbbb")),
            ("anthropic_key", "sk-ant-abcdefghijklmnopqrstuvwxyz0123456789"),
            ("slack_bot_token", "xoxb-1234567890-abcdef-ghijkl"),
            ("bearer_token", "Bearer abcdef0123456789ABCDEF=="),
            ("jwt", "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"),
            ("private_key", "-----BEGIN RSA PRIVATE KEY-----"),
            ("generic_secret", "password = supersecret123"),
        ]
    }

    #[test]
    fn baked_in_rules_compile() {
        let r = compile_rules(DEFAULT_RULES_YAML).expect("baked-in rules compile");
        assert!(!r.is_empty(), "baked-in ruleset is empty");
    }

    #[test]
    fn frames_are_scrubbed_like_the_stack() {
        let mut env: s10_schema::envelope::SignalEnvelope =
            serde_json::from_value(serde_json::json!({
                "kind": "bug", "signal_id": s10_schema::ulid::Ulid::generate(),
                "occurred_at": "2026-10-01T00:00:00Z",
                "bug": { "frames": [{ "path": "/home/ada@example.com/a.py", "function": "f" }] },
            }))
            .unwrap();
        assert!(!scrub_envelope(&mut env).is_empty());
        let frame = &env.bug.unwrap().frames[0];
        assert!(!frame.path.as_deref().unwrap().contains("ada@"));
        assert_eq!(frame.function.as_deref(), Some("f"));
    }

    #[test]
    fn every_documented_rule_has_a_fixture() {
        let rules = compile_rules(DEFAULT_RULES_YAML).unwrap();
        let labelled: std::collections::BTreeSet<_> =
            rules.iter().map(|r| r.label.as_str()).collect();
        let fixtured: std::collections::BTreeSet<_> = fixtures().iter().map(|(l, _)| *l).collect();
        let missing: Vec<_> = labelled.difference(&fixtured).collect();
        assert!(
            missing.is_empty(),
            "rules without test fixtures: {:?}",
            missing
        );
    }

    #[test]
    fn each_fixture_redacts() {
        for (label, fixture) in fixtures() {
            let (out, hits) = scrub_with_audit(fixture);
            assert!(
                hits.contains_key(label),
                "fixture for {} did not redact: input={:?} output={:?} hits={:?}",
                label,
                fixture,
                out,
                hits
            );
            assert!(
                out.contains(&format!("[REDACTED:{}]", label)),
                "fixture for {} did not insert [REDACTED:{}] marker: output={:?}",
                label,
                label,
                out
            );
        }
    }

    #[test]
    fn keep_prefix_preserves_header_name() {
        let (out, _) = scrub_with_audit("Authorization: Bearer xyz.abc.def0123456789==");
        assert!(
            out.starts_with("Authorization: Bearer "),
            "prefix lost: {}",
            out
        );
        assert!(
            out.contains("[REDACTED:auth_header]"),
            "marker missing: {}",
            out
        );
    }

    #[test]
    fn no_match_passes_through() {
        let (out, hits) = scrub_with_audit("hello world, just normal text 12345");
        assert_eq!(out, "hello world, just normal text 12345");
        assert!(hits.is_empty());
    }

    #[test]
    fn invalid_yaml_falls_back_safely() {
        let r = compile_rules("not: [valid: yaml: at all");
        assert!(r.is_err());
    }

    fn envelope_from(json: serde_json::Value) -> s10_schema::envelope::SignalEnvelope {
        serde_json::from_value(json).expect("test envelope parses")
    }

    #[test]
    fn ai_generation_span_object_body_is_scrubbed() {
        let mut env = envelope_from(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "span",
            "name": "ai.generation",
            "body": {
                "prompt": concat!("use key sk-aaaaaaaaaaaaaaaaaaaa", "T3BlbkFJbbbbbbbbbbbbbbbbbbbb please"),
                "completion": "email me at john.doe@example.com",
                "nested": { "untouched": concat!("sk-aaaaaaaaaaaaaaaaaaaa", "T3BlbkFJbbbbbbbbbbbbbbbbbbbb") }
            }
        }));
        let hits = scrub_envelope(&mut env);
        assert!(hits.contains_key("openai_key"), "hits: {hits:?}");
        assert!(hits.contains_key("email"), "hits: {hits:?}");
        let body = env.body.as_ref().unwrap();
        assert!(body["prompt"]
            .as_str()
            .unwrap()
            .contains("[REDACTED:openai_key]"));
        assert!(body["completion"]
            .as_str()
            .unwrap()
            .contains("[REDACTED:email]"));
        // Only one level deep. Nested objects pass through untouched.
        assert!(body["nested"]["untouched"]
            .as_str()
            .unwrap()
            .contains("sk-"));
    }

    #[test]
    fn non_generation_span_body_is_untouched() {
        let mut env = envelope_from(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "span",
            "name": "http.server.request",
            "body": { "note": "email me at john.doe@example.com" }
        }));
        let hits = scrub_envelope(&mut env);
        assert!(hits.is_empty());
        assert_eq!(
            env.body.as_ref().unwrap()["note"].as_str().unwrap(),
            "email me at john.doe@example.com"
        );
    }

    #[test]
    fn log_object_body_string_values_are_scrubbed() {
        // Bug/Log already scrubbed string bodies; object bodies now get the
        // same one-level treatment.
        let mut env = envelope_from(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "log",
            "name": "request failed",
            "body": { "detail": "Authorization: Bearer abc.def.ghiJKLmnoPQR012345==" }
        }));
        let hits = scrub_envelope(&mut env);
        assert!(hits.contains_key("auth_header"), "hits: {hits:?}");
        assert!(env.body.as_ref().unwrap()["detail"]
            .as_str()
            .unwrap()
            .contains("[REDACTED:auth_header]"));
    }
}
