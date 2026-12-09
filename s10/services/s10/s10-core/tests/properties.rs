//! Property tests: generate thousands of inputs (including hostile ones) and
//! check rules that must hold for all of them. This is fuzzing that runs on
//! stable Rust as part of `cargo test`. The cargo-fuzz targets in `fuzz/` go
//! deeper but need nightly.

use std::collections::HashMap;

use proptest::prelude::*;
use s10_core::auth::tenant_for_key;
use s10_core::fingerprint::compute_fingerprint;
use s10_core::rbac::fuzz_route;
use s10_core::scrub::scrub;

/// Strings that look like what attackers and real stack traces send.
fn nasty_string() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[ -~]{0,200}",
        "(/[a-zA-Z0-9_.%-]{0,20}){0,10}(\\?[a-z=&0-9]{0,30})?",
        "[a-z.]{1,20}@[a-z]{1,10}\\.(com|io)",
        "\\PC{0,50}",
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn scrub_never_panics_and_is_stable(input in nasty_string()) {
        let once = scrub(&input);
        // Scrubbing scrubbed text changes nothing: there's nothing left to find.
        prop_assert_eq!(scrub(&once), once.clone());
    }

    #[test]
    fn scrub_removes_any_email(user in "[a-z]{1,12}", host in "[a-z]{1,12}", noise in "[ a-z]{0,20}") {
        let email = format!("{user}@{host}.com");
        let out = scrub(&format!("{noise} {email} {noise}"));
        prop_assert!(!out.contains(&email), "leaked {} in {}", email, out);
    }

    #[test]
    fn fingerprint_never_panics_and_is_short_hex(msg in nasty_string(), stack in proptest::option::of(nasty_string())) {
        let fp = compute_fingerprint(&msg, stack.as_deref());
        prop_assert_eq!(fp.len(), 16);
        prop_assert!(fp.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn line_numbers_do_not_change_the_fingerprint(line_a in 1u32..100_000, line_b in 1u32..100_000, col in 1u32..500) {
        let stack = |l: u32| format!("TypeError: x\n    at render (https://app.example.com/main.js:{l}:{col})\n    at main (https://app.example.com/main.js:1:1)");
        prop_assert_eq!(
            compute_fingerprint("TypeError: x", Some(&stack(line_a))),
            compute_fingerprint("TypeError: x", Some(&stack(line_b)))
        );
    }

    #[test]
    fn fuzz_route_never_leaks_numeric_ids(prefix in "[a-z]{1,10}", id in 10u64..u64::MAX, rest in "[a-z]{0,10}") {
        let route = format!("/{prefix}/{id}/{rest}?token={id}");
        let out = fuzz_route(&route);
        prop_assert!(!out.contains(&id.to_string()), "{} -> {}", route, out);
        prop_assert!(!out.contains('?'));
    }

    #[test]
    fn fuzz_route_never_panics(input in nasty_string()) {
        let _ = fuzz_route(&input);
    }

    #[test]
    fn only_the_exact_key_authenticates(key in "[a-zA-Z0-9_]{8,40}", guess in "[a-zA-Z0-9_]{0,41}") {
        let keys = HashMap::from([("tenant".to_string(), key.clone())]);
        prop_assert_eq!(tenant_for_key(&key, &keys), Some("tenant"));
        if guess != key {
            prop_assert_eq!(tenant_for_key(&guess, &keys), None);
        }
    }
}
