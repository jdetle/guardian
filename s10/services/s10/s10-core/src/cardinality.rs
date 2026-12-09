//! Limits how many distinct values each (tenant, kind, name) can have. Checked
//! at ingest: at most 500 distinct attribute-key combinations per name.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const CARDINALITY_CAP: usize = 500;

#[derive(Debug, Clone)]
pub struct CardinalityRejection {
    pub cap: usize,
    pub distinct_combos: usize,
    pub attribute_keys_sorted: String,
    pub message: String,
}

/// Keeps the counts in memory. Safe to share between threads, but each ingest
/// replica has its own copy, so with several replicas the real limit is
/// higher than the cap.
#[derive(Clone, Default)]
pub struct CardinalityGuard {
    inner: Arc<Mutex<HashMap<SeriesKey, HashSet<String>>>>,
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
struct SeriesKey {
    tenant_id: String,
    kind: String,
    name: String,
}

impl CardinalityGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns Ok(()) if within cap, Err(reason) if rejected.
    pub fn check_and_record(
        &self,
        tenant_id: &str,
        kind: &str,
        name: &str,
        attr_keys: &[&str],
    ) -> Result<(), CardinalityRejection> {
        let mut sorted_keys = attr_keys.to_vec();
        sorted_keys.sort_unstable();
        let attr_keys_str = sorted_keys.join(",");

        let series = SeriesKey {
            tenant_id: tenant_id.to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
        };

        let mut guard = self.inner.lock().expect("cardinality mutex poisoned");
        let set = guard.entry(series).or_default();
        let distinct_before = set.len();
        let is_new_combo = set.insert(attr_keys_str.clone());
        let distinct_after = set.len();

        if distinct_after > CARDINALITY_CAP {
            // Undo the insert so repeated rejects can't keep growing memory.
            if is_new_combo {
                set.remove(&attr_keys_str);
            }
            return Err(CardinalityRejection {
                cap: CARDINALITY_CAP,
                distinct_combos: distinct_before,
                attribute_keys_sorted: attr_keys_str,
                message: format!(
                    "cardinality cap ({CARDINALITY_CAP}) exceeded for ({tenant_id}, {kind}, {name}): \
                     {distinct_after} distinct label combos"
                ),
            });
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_the_cap_is_allowed_and_one_more_is_not() {
        let g = CardinalityGuard::new();
        let keys: Vec<String> = (0..=CARDINALITY_CAP).map(|i| format!("k{i}")).collect();
        for k in &keys[..CARDINALITY_CAP] {
            assert!(g.check_and_record("t", "event", "e", &[k]).is_ok(), "{k}");
        }
        let err = g
            .check_and_record("t", "event", "e", &[&keys[CARDINALITY_CAP]])
            .unwrap_err();
        assert_eq!(err.distinct_combos, CARDINALITY_CAP);
        // A combo we've already seen is still fine at the cap.
        assert!(g.check_and_record("t", "event", "e", &[&keys[0]]).is_ok());
        // The refused combo wasn't remembered, so it's refused again.
        assert!(g
            .check_and_record("t", "event", "e", &[&keys[CARDINALITY_CAP]])
            .is_err());
    }

    #[test]
    fn key_order_does_not_matter_and_series_are_separate() {
        let g = CardinalityGuard::new();
        g.check_and_record("t", "event", "e", &["a", "b"]).unwrap();
        g.check_and_record("t", "event", "e", &["b", "a"]).unwrap();
        assert_eq!(g.inner.lock().unwrap().values().next().unwrap().len(), 1);
        g.check_and_record("other", "event", "e", &["a"]).unwrap();
        g.check_and_record("t", "event", "other", &["a"]).unwrap();
        assert_eq!(g.inner.lock().unwrap().len(), 3);
    }
}
