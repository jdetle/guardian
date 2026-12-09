//! Raw bytes into the Sentry envelope parser, as any Sentry SDK (or attacker)
//! can send them to `/api/{project}/envelope/`.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (envs, _) = s10_ingest::adapters::sentry::parse_sentry_envelope(data, "t");
    for mut env in envs {
        // Everything downstream of the parser must cope with what it produced.
        s10_core::scrub::scrub_envelope(&mut env);
        s10_core::fingerprint::ensure_fingerprint(&mut env);
        serde_json::to_string(&env).expect("a parsed envelope must serialize");
    }
});
