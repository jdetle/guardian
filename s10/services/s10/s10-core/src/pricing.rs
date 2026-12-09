//! Model pricing for estimating LLM spend from token counts.
//!
//! Rates are loaded once at process start. By default the baked-in table
//! (`services/s10/pricing.yaml`) is used. Set `S10_PRICING_PATH=/path/to/
//! pricing.yaml` to override.
//!
//! Works the same as the console's `lib/llm-cost.ts`: prices are USD per 1M
//! tokens, matched by provider and the longest model-id prefix, with a
//! fallback rate for unknown models. We only estimate when a signal has no
//! recorded `cost_usd`. A recorded cost always wins (see `pg_store::llm_cost`).
//!
//! To change a rate, edit `pricing.yaml` and keep the per-row test in this
//! file passing. CI fails if a row doesn't price the way its test expects.

use once_cell::sync::Lazy;
use serde::Deserialize;
use std::path::Path;

const DEFAULT_PRICING_YAML: &str = include_str!("../../pricing.yaml");

#[derive(Debug, Deserialize)]
struct PricingFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    fallback: Option<Rate>,
    rates: Vec<RateRow>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct Rate {
    input_per_m: f64,
    output_per_m: f64,
}

#[derive(Debug, Deserialize)]
struct RateRow {
    provider: String,
    model_prefix: String,
    input_per_m: f64,
    output_per_m: f64,
}

#[derive(Debug)]
struct PricingTable {
    rates: Vec<RateRow>,
    fallback: Option<Rate>,
}

static TABLE: Lazy<PricingTable> = Lazy::new(load_table);

fn load_table() -> PricingTable {
    let yaml = match std::env::var("S10_PRICING_PATH") {
        Ok(path) if !path.is_empty() => match std::fs::read_to_string(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(path = %path, error = %e, "failed to read S10_PRICING_PATH; falling back to baked-in pricing");
                DEFAULT_PRICING_YAML.to_string()
            }
        },
        _ => DEFAULT_PRICING_YAML.to_string(),
    };
    parse_table(&yaml).unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to parse pricing table; LLM cost estimates disabled (recorded cost_usd still honored)");
        PricingTable {
            rates: Vec::new(),
            fallback: None,
        }
    })
}

fn parse_table(yaml: &str) -> anyhow::Result<PricingTable> {
    let parsed: PricingFile = serde_yaml::from_str(yaml)?;
    if parsed.version != 1 {
        anyhow::bail!("unsupported pricing version: {}", parsed.version);
    }
    Ok(PricingTable {
        rates: parsed.rates,
        fallback: parsed.fallback,
    })
}

fn rate_for(table: &PricingTable, provider: &str, model: &str) -> Option<Rate> {
    let provider = provider.trim().to_ascii_lowercase();
    let model = model.trim().to_ascii_lowercase();
    // Longest matching prefix wins so e.g. `gpt-4o-mini` beats `gpt-4o`.
    table
        .rates
        .iter()
        .filter(|r| r.provider == provider && model.starts_with(&r.model_prefix))
        .max_by_key(|r| r.model_prefix.len())
        .map(|r| Rate {
            input_per_m: r.input_per_m,
            output_per_m: r.output_per_m,
        })
        .or(table.fallback)
}

/// Estimate the USD cost of LLM usage from token counts. Returns `None` only
/// if the table failed to load (no rows and no fallback) or both token counts
/// are zero. Callers read `None` as "don't change the recorded cost".
pub fn estimate_cost_usd(
    provider: &str,
    model: &str,
    input_tokens: i64,
    output_tokens: i64,
) -> Option<f64> {
    if input_tokens <= 0 && output_tokens <= 0 {
        return None;
    }
    let rate = rate_for(&TABLE, provider, model)?;
    let cost = (input_tokens.max(0) as f64 / 1_000_000.0) * rate.input_per_m
        + (output_tokens.max(0) as f64 / 1_000_000.0) * rate.output_per_m;
    // Round to 6 decimal places: finer than a cent, without float noise. The
    // console does the same.
    Some((cost * 1_000_000.0).round() / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> PricingTable {
        parse_table(DEFAULT_PRICING_YAML).expect("baked-in pricing.yaml must parse")
    }

    #[test]
    fn baked_in_table_parses_with_fallback() {
        let t = table();
        assert!(!t.rates.is_empty());
        let fb = t.fallback.expect("fallback rate required");
        assert_eq!(fb.input_per_m, 3.0);
        assert_eq!(fb.output_per_m, 15.0);
    }

    #[test]
    fn every_row_resolves_via_its_own_prefix() {
        // Look up each YAML row using its own prefix as the model id. It must
        // get its own rates, not a shorter row's and not the fallback. This
        // catches a new row being hidden by another one.
        let t = table();
        for row in &t.rates {
            let got = rate_for(&t, &row.provider, &row.model_prefix)
                .unwrap_or_else(|| panic!("no rate for {}/{}", row.provider, row.model_prefix));
            assert_eq!(
                (got.input_per_m, got.output_per_m),
                (row.input_per_m, row.output_per_m),
                "row {}/{} shadowed by another prefix",
                row.provider,
                row.model_prefix
            );
        }
    }

    #[test]
    fn longest_prefix_wins() {
        let t = table();
        let mini = rate_for(&t, "openai", "gpt-4o-mini-2024-07-18").unwrap();
        assert_eq!(mini.input_per_m, 0.15);
        let full = rate_for(&t, "openai", "gpt-4o-2024-08-06").unwrap();
        assert_eq!(full.input_per_m, 2.5);
    }

    #[test]
    fn unknown_model_and_provider_fall_back() {
        let t = table();
        let r = rate_for(&t, "anthropic", "claude-totally-new").unwrap();
        assert_eq!((r.input_per_m, r.output_per_m), (3.0, 15.0));
        let r = rate_for(&t, "somevendor", "mystery-model").unwrap();
        assert_eq!((r.input_per_m, r.output_per_m), (3.0, 15.0));
    }

    #[test]
    fn provider_and_model_match_case_insensitively() {
        let t = table();
        let r = rate_for(&t, "Anthropic", "Claude-Haiku-4-5").unwrap();
        assert_eq!((r.input_per_m, r.output_per_m), (1.0, 5.0));
    }

    #[test]
    fn estimate_uses_per_million_rates_and_rounds() {
        // 120 in + 80 out on claude-haiku-4: 120/1M*1 + 80/1M*5 = 0.00052.
        let got = estimate_cost_usd("anthropic", "claude-haiku-4-5", 120, 80).unwrap();
        assert!((got - 0.00052).abs() < 1e-9, "got {got}");
    }

    #[test]
    fn estimate_none_for_zero_tokens() {
        assert!(estimate_cost_usd("anthropic", "claude-haiku-4-5", 0, 0).is_none());
    }

    #[test]
    fn negative_tokens_clamp_to_zero() {
        let got = estimate_cost_usd("anthropic", "claude-haiku-4-5", -5, 80).unwrap();
        assert!((got - 0.0004).abs() < 1e-9, "got {got}");
    }
}
