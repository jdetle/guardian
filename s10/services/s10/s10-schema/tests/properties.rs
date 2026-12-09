//! Property tests for the wire types: hostile input must be rejected cleanly,
//! never panic, and anything accepted must really be well-formed.

use proptest::prelude::*;
use s10_schema::envelope::SignalEnvelope;
use s10_schema::ulid::Ulid;

const CROCKFORD: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

proptest! {
    #![proptest_config(ProptestConfig::with_cases(5_000))]

    #[test]
    fn accepted_ulids_are_always_well_formed(input in prop_oneof![any::<String>(), "[0-9A-Za-z]{24,28}", "[0-7][0-9A-HJKMNP-TV-Z]{25}"]) {
        if let Ok(u) = Ulid::new(input) {
            let s = u.as_str();
            prop_assert_eq!(s.len(), 26);
            prop_assert!(s.chars().all(|c| CROCKFORD.contains(c)));
            prop_assert!(s.as_bytes()[0] <= b'7');
        }
    }

    #[test]
    fn generated_ulids_parse_back(_i in 0..100u8) {
        let u = Ulid::generate();
        prop_assert_eq!(Ulid::new(u.as_str()).unwrap(), u);
    }

    #[test]
    fn envelope_parsing_never_panics(input in any::<String>()) {
        let _ = serde_json::from_str::<SignalEnvelope>(&input);
    }

    #[test]
    fn envelope_parsing_never_panics_on_near_valid_json(
        kind in prop_oneof![Just("event".to_string()), Just("bug".to_string()), Just("span".to_string()), Just("metric".to_string()), Just("log".to_string()), "[a-z]{0,8}"],
        name in any::<String>(),
        ts in prop_oneof![Just("2026-10-07T12:00:00Z".to_string()), any::<String>()],
        measurement in any::<f64>(),
    ) {
        let line = serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HWZXBSC00000000000000000",
            "occurred_at": ts,
            "kind": kind,
            "name": name,
            "measurements": {"m": measurement},
        });
        let _ = serde_json::from_str::<SignalEnvelope>(&line.to_string());
    }
}
