//! Per-source consent gating.
//!
//! Forwarded vendor signals carry a `consent` object. An envelope is dropped
//! before WAL when its `source` depends on a consent purpose the envelope
//! explicitly withholds. First-party (`own`) and contractual/operational
//! sources (Stripe, GitHub, Sentry) are never gated.

use crate::envelope::SignalEnvelope;

/// The consent purpose a source's data depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentPurpose {
    /// No consent required — first-party, contractual, or operational data.
    None,
    Analytics,
    Marketing,
}

/// Map a source name to the consent purpose it requires.
pub fn required_purpose(source: &str) -> ConsentPurpose {
    match source {
        "ga4" | "posthog" | "plausible" | "mixpanel" | "amplitude" | "segment" => {
            ConsentPurpose::Analytics
        }
        "meta" => ConsentPurpose::Marketing,
        // "own", "stripe", "github", "sentry", … — never gated.
        _ => ConsentPurpose::None,
    }
}

/// Returns `true` if the envelope may be persisted. An envelope is rejected
/// only when its source requires a purpose its `consent` object explicitly
/// withholds; a missing `consent` object is treated as consented.
pub fn allows(env: &SignalEnvelope) -> bool {
    let Some(consent) = &env.consent else {
        return true;
    };
    match required_purpose(&env.source) {
        ConsentPurpose::None => true,
        ConsentPurpose::Analytics => consent.analytics,
        ConsentPurpose::Marketing => consent.marketing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::Consent;

    fn env_with(source: &str, consent: Option<Consent>) -> SignalEnvelope {
        let mut e: SignalEnvelope = serde_json::from_str(
            r#"{"schema_version":"s10/2","signal_id":"01HX0000000000000000000000",
                "occurred_at":"2026-05-17T00:00:00Z","kind":"event"}"#,
        )
        .unwrap();
        e.source = source.to_string();
        e.consent = consent;
        e
    }

    #[test]
    fn missing_consent_is_allowed() {
        assert!(allows(&env_with("ga4", None)));
    }

    #[test]
    fn analytics_source_dropped_without_analytics_consent() {
        let c = Consent {
            analytics: false,
            ..Consent::default()
        };
        assert!(!allows(&env_with("ga4", Some(c))));
    }

    #[test]
    fn marketing_source_needs_marketing_consent() {
        let c = Consent {
            marketing: false,
            ..Consent::default()
        };
        assert!(!allows(&env_with("meta", Some(c))));
        // analytics-only withdrawal does not affect a marketing source
        let c2 = Consent {
            analytics: false,
            ..Consent::default()
        };
        assert!(allows(&env_with("meta", Some(c2))));
    }

    #[test]
    fn contractual_source_never_gated() {
        let c = Consent {
            analytics: false,
            marketing: false,
            performance: false,
            functional: false,
        };
        assert!(allows(&env_with("stripe", Some(c))));
    }
}
