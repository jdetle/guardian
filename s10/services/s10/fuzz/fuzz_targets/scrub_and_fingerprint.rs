//! Free text through the PII scrubber, route fuzzer and fingerprinter.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let once = s10_core::scrub::scrub(text);
    assert_eq!(
        s10_core::scrub::scrub(&once),
        once,
        "scrub must be idempotent"
    );
    let _ = s10_core::rbac::fuzz_route(text);
    let fp = s10_core::fingerprint::compute_fingerprint(text, Some(text));
    assert_eq!(fp.len(), 16);
    let _ = s10_schema::ulid::Ulid::new(text);
});
